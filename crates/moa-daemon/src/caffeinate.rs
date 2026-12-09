//! The keep-awake switch's machine side ([`moa_core::caffeinate`] holds its decisions): the
//! folder every brain shares, `<state dir>/caffeinate/`, read and written here, and the
//! keep-awake process, behind [`KeepAwake`].
//!
//! The folder holds `on` (the switch is on; it holds `hand` when switched on by hand while
//! nothing worked, until work starts), `declined` ("not now" for this stretch of work),
//! `asked` (a brain has toasted the question this stretch) and `busy/<brain>` for each brain
//! with working agents, holding its daemon's pid. A busy file whose pid isn't a live process
//! is left over from a daemon that died: it counts as absent.

use std::ffi::OsStr;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use moa_core::caffeinate::Shared;
use moa_core::effect::CaffeinateFile;
use moa_platform::fs::write_if_changed;
use moa_platform::{Spawner, which};

/// How often the folder is read again whatever the watch hears: a brain's daemon that died
/// leaves its busy file, and only a read notices its pid has gone. It also bounds what a
/// change the watch can't hear costs (see [`watched`]).
pub const REREAD: Duration = Duration::from_secs(30);

const ON: &str = "on";
/// What `on` holds when switched on by hand while nothing worked.
const BY_HAND: &str = "hand";
const DECLINED: &str = "declined";
const ASKED: &str = "asked";
const BUSY: &str = "busy";

/// The process that keeps the machine awake while it runs.
pub trait KeepAwake: Send {
    /// This machine has the program.
    fn available(&self) -> bool;
    /// Starts it, unless it already runs.
    fn hold(&mut self) -> io::Result<()>;
    /// Stops it, if it runs.
    fn release(&mut self);
}

/// What the daemon's core needs to share the switch: the folder, the name this brain's busy
/// file goes by (its brain's), the pid it holds (the daemon's), and the keep-awake process.
pub struct CaffeinateOptions {
    pub dir: PathBuf,
    pub brain: String,
    pub pid: u32,
    pub keep_awake: Box<dyn KeepAwake>,
}

/// The program, by platform: macOS's `caffeinate`, systemd's `systemd-inhibit`. Elsewhere
/// there is none, and the switch can't be had.
#[cfg(target_os = "macos")]
const PROGRAM: Option<&str> = Some("caffeinate");
#[cfg(target_os = "linux")]
const PROGRAM: Option<&str> = Some("systemd-inhibit");
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const PROGRAM: Option<&str> = None;

/// The program's arguments: it keeps the machine from idle sleep until `pid` (the daemon)
/// exits, so a daemon that dies never leaves the machine held.
fn program_args(pid: u32) -> Vec<String> {
    if cfg!(target_os = "macos") {
        vec!["-i".into(), "-w".into(), pid.to_string()]
    } else {
        vec![
            "--what=idle".into(),
            "--mode=block".into(),
            "--who=moa".into(),
            "--why=agents are working".into(),
            "tail".into(),
            format!("--pid={pid}"),
            "-f".into(),
            "/dev/null".into(),
        ]
    }
}

/// The platform's keep-awake program, found on `PATH`, run while held.
pub struct SystemKeepAwake {
    program: Option<PathBuf>,
    /// Whose exit ends the program: the daemon's.
    pid: u32,
    child: Option<Child>,
}

impl SystemKeepAwake {
    /// The program on this process's `PATH`, ended with this process. Under the test runner
    /// it is never looked for (L8's tripwire): a test's daemon can't keep the machine awake.
    pub fn new() -> SystemKeepAwake {
        let path = std::env::var_os("PATH");
        let path = path
            .as_deref()
            .filter(|_| !moa_platform::paths::under_test());
        SystemKeepAwake::on_path(path, std::process::id())
    }

    /// The program on `path`, ended when `pid` exits.
    fn on_path(path: Option<&OsStr>, pid: u32) -> SystemKeepAwake {
        SystemKeepAwake {
            program: PROGRAM.and_then(|name| which(name, path)),
            pid,
            child: None,
        }
    }

    /// The running program's pid.
    #[cfg(test)]
    fn child_pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
}

impl Default for SystemKeepAwake {
    fn default() -> SystemKeepAwake {
        SystemKeepAwake::new()
    }
}

impl KeepAwake for SystemKeepAwake {
    fn available(&self) -> bool {
        self.program.is_some()
    }

    fn hold(&mut self) -> io::Result<()> {
        if let Some(child) = &mut self.child {
            // Still running: held already. One that ended by itself is started again.
            if matches!(child.try_wait(), Ok(None)) {
                return Ok(());
            }
            self.release();
        }
        let Some(program) = &self.program else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no keep-awake program here",
            ));
        };
        let mut cmd = Command::new(program);
        cmd.args(program_args(self.pid))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.child = Some(Spawner.spawn(&mut cmd)?);
        Ok(())
    }

    fn release(&mut self) {
        // Never waited for elsewhere, so its pid is still its own until the wait here.
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for SystemKeepAwake {
    fn drop(&mut self) {
        self.release();
    }
}

/// The folder as it is now, seen by `brain`: whether `on` (and its by-hand marker),
/// `declined` and `asked` are there, and whether another brain's busy file names a live
/// process. `available` is left false: it is the [`KeepAwake`]'s to say.
pub fn read_shared(dir: &Path, brain: &str) -> Shared {
    let on = std::fs::read_to_string(dir.join(ON));
    Shared {
        on: on.is_ok() || dir.join(ON).exists(),
        on_by_hand: on.is_ok_and(|text| text.trim() == BY_HAND),
        declined: dir.join(DECLINED).exists(),
        asked: dir.join(ASKED).exists(),
        others_busy: others_busy(&dir.join(BUSY), brain),
        available: false,
    }
}

/// A busy file other than `brain`'s whose pid runs. A write's temporary file (a dot file)
/// isn't one.
fn others_busy(busy: &Path, brain: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(busy) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        !name.starts_with('.')
            && name != brain
            && std::fs::read_to_string(entry.path())
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
                .is_some_and(|pid| {
                    pid != 0 && moa_platform::proc::running(pid) && wrote(pid, &entry.path())
                })
    })
}

/// Whether `pid` could have written the busy file at `path`: it started before the file was
/// last written. A pid that died with its file there (a crash, a power cut) and was handed to
/// another process since, after a reboot most likely, started after it and doesn't count.
/// Either time unknown: it counts, as a running pid always did.
fn wrote(pid: u32, path: &Path) -> bool {
    let written = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    match (moa_platform::proc::started(pid), written) {
        // A second's slack for a clock's or a file system's coarse time.
        (Some(started), Some(written)) => started <= written + Duration::from_secs(1),
        _ => true,
    }
}

/// Puts `file` in the folder (`present`) or takes it out: `busy/<brain>` holds `pid`. The
/// folders are made, closed to other users, when missing; a file is written whole, through a
/// temporary file and a rename, so a reader never sees half of one.
pub fn write(
    dir: &Path,
    file: CaffeinateFile,
    present: bool,
    brain: &str,
    pid: u32,
) -> io::Result<()> {
    let (path, text) = match file {
        CaffeinateFile::On => (dir.join(ON), String::new()),
        CaffeinateFile::OnByHand => (dir.join(ON), format!("{BY_HAND}\n")),
        CaffeinateFile::Declined => (dir.join(DECLINED), String::new()),
        CaffeinateFile::Asked => (dir.join(ASKED), String::new()),
        CaffeinateFile::Busy => (dir.join(BUSY).join(brain), format!("{pid}\n")),
    };
    if !present {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if let Some(parent) = path.parent() {
        make_dir(parent)?;
    }
    write_if_changed(&path, &text).map(|_| ())
}

/// `dir` and its missing parents, mode 0700.
pub(crate) fn make_dir(dir: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// What a watch on the folder follows: `on`, `declined`, `asked`, `busy`, and each busy file there
/// now. On macOS a file added to `busy/` is heard through the folder's own change; Linux
/// hears only the names it was given, so a brain's first busy file is heard at the next
/// [`REREAD`].
pub(crate) fn watched(dir: &Path) -> Vec<(PathBuf, std::ffi::OsString)> {
    let busy = dir.join(BUSY);
    let mut entries: Vec<_> = [ON, DECLINED, ASKED, BUSY]
        .into_iter()
        .map(|name| (dir.to_path_buf(), name.into()))
        .collect();
    if let Ok(files) = std::fs::read_dir(&busy) {
        entries.extend(files.flatten().map(|f| (busy.clone(), f.file_name())));
    }
    entries
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn tmp() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap()
    }

    /// A pid that has exited and been reaped.
    fn dead_pid() -> u32 {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    /// Focus 1: a brain's daemon died with its busy file there. Its pid is dead, so the file
    /// counts as absent.
    #[test]
    fn read_shared_ignores_a_dead_pid() {
        let root = tmp();
        let dir = root.path().join("caffeinate");
        write(&dir, CaffeinateFile::Busy, true, "gone", dead_pid()).unwrap();
        // Not a pid at all, and a write's temporary file: neither counts either.
        std::fs::write(dir.join("busy/garbled"), "not a pid").unwrap();
        let tmp_file = format!(".other.{}.tmp", std::process::id());
        std::fs::write(
            dir.join("busy").join(tmp_file),
            std::process::id().to_string(),
        )
        .unwrap();
        assert_eq!(read_shared(&dir, "here"), Shared::default());
        // No folder at all: nothing is on.
        assert_eq!(
            read_shared(&root.path().join("none"), "here"),
            Shared::default()
        );
    }

    #[test]
    fn read_shared_sees_another_live_brain() {
        let root = tmp();
        let dir = root.path().join("caffeinate");
        let me = std::process::id();
        // This brain's own file isn't another's.
        write(&dir, CaffeinateFile::Busy, true, "here", me).unwrap();
        assert!(!read_shared(&dir, "here").others_busy);
        write(&dir, CaffeinateFile::Busy, true, "there", me).unwrap();
        write(&dir, CaffeinateFile::OnByHand, true, "here", me).unwrap();
        write(&dir, CaffeinateFile::Declined, true, "here", me).unwrap();
        write(&dir, CaffeinateFile::Asked, true, "here", me).unwrap();
        assert_eq!(
            read_shared(&dir, "here"),
            Shared {
                on: true,
                on_by_hand: true,
                declined: true,
                asked: true,
                others_busy: true,
                available: false
            }
        );
        // A plain `on` over the marked one: the marker goes.
        write(&dir, CaffeinateFile::On, true, "here", me).unwrap();
        let read = read_shared(&dir, "here");
        assert!(read.on && !read.on_by_hand, "{read:?}");
        // Each goes again, a missing one too; removing a marked `on` removes `on`.
        write(&dir, CaffeinateFile::OnByHand, true, "here", me).unwrap();
        write(&dir, CaffeinateFile::Busy, false, "there", me).unwrap();
        write(&dir, CaffeinateFile::Busy, false, "there", me).unwrap();
        write(&dir, CaffeinateFile::OnByHand, false, "here", me).unwrap();
        write(&dir, CaffeinateFile::On, false, "here", me).unwrap();
        write(&dir, CaffeinateFile::Declined, false, "here", me).unwrap();
        write(&dir, CaffeinateFile::Asked, false, "here", me).unwrap();
        assert_eq!(read_shared(&dir, "here"), Shared::default());
    }

    #[test]
    fn write_is_atomic_and_creates_the_folder() {
        let root = tmp();
        let dir = root.path().join("state/caffeinate");
        write(&dir, CaffeinateFile::Busy, true, "here", 4242).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("busy/here")).unwrap(),
            "4242\n"
        );
        write(&dir, CaffeinateFile::On, true, "here", 4242).unwrap();
        assert!(dir.join("on").exists());
        for folder in [&dir, &dir.join("busy")] {
            let mode = std::fs::metadata(folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{folder:?}");
        }
        // Written through a temporary file and a rename, which leaves nothing behind.
        let names = |d: &Path| -> Vec<String> {
            let mut n: Vec<String> = std::fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            n.sort();
            n
        };
        assert_eq!(names(&dir), ["busy", "on"]);
        assert_eq!(names(&dir.join("busy")), ["here"]);
        // A rename puts a new file in place: the old one is never rewritten in place.
        use std::os::unix::fs::MetadataExt as _;
        let before = std::fs::metadata(dir.join("busy/here")).unwrap().ino();
        write(&dir, CaffeinateFile::Busy, true, "here", 4343).unwrap();
        let after = std::fs::metadata(dir.join("busy/here")).unwrap().ino();
        assert_ne!(before, after);
        assert_eq!(
            std::fs::read_to_string(dir.join("busy/here")).unwrap(),
            "4343\n"
        );
    }

    /// A folder holding a stand-in for the platform's program: `sleep 30`.
    fn fake_program(root: &Path) -> PathBuf {
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let program = bin.join(PROGRAM.expect("a platform with a keep-awake program"));
        std::fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        bin
    }

    #[test]
    fn release_kills_the_child() {
        let root = tmp();
        let bin = fake_program(root.path());
        let mut keep = SystemKeepAwake::on_path(Some(bin.as_os_str()), std::process::id());
        assert!(keep.available());
        keep.hold().unwrap();
        let pid = keep.child_pid().expect("the program runs");
        assert!(moa_platform::proc::running(pid));
        // Held already: no second one.
        keep.hold().unwrap();
        assert_eq!(keep.child_pid(), Some(pid));
        keep.release();
        assert_eq!(keep.child_pid(), None);
        // Killed and reaped: gone, not a zombie.
        assert!(!moa_platform::pid_alive(pid));
        // Dropping a held one releases it too.
        keep.hold().unwrap();
        let pid = keep.child_pid().unwrap();
        drop(keep);
        assert!(!moa_platform::pid_alive(pid));
    }

    #[test]
    fn unavailable_when_the_program_is_missing() {
        let root = tmp();
        let mut keep = SystemKeepAwake::on_path(Some(root.path().as_os_str()), 1);
        assert!(!keep.available());
        assert!(keep.hold().is_err());
        keep.release();
        assert!(!SystemKeepAwake::on_path(None, 1).available());
        // Under the test runner the real program is never looked for.
        if moa_platform::paths::under_test() {
            assert!(!SystemKeepAwake::new().available());
        }
    }
}

#[cfg(test)]
#[path = "caffeinate_tests.rs"]
mod daemon_tests;
