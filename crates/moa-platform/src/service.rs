//! `moa service install|uninstall`: register a brain's daemon with launchd (macOS) or
//! `systemd --user` (Linux) so it starts at login. A sandboxed `Paths` writes the file but
//! never registers it.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::Duration;

use crate::paths::{Paths, PathsError, ensure_private_dir, under_test};
use crate::spawn::Spawner;
use crate::sys;

#[derive(Debug)]
pub enum ServiceError {
    NixStore,
    NotAbsolute(PathBuf),
    NotAllowed(PathsError),
    /// The log folder couldn't be made, or isn't a private folder of ours.
    LogDir(PathsError),
    /// The tripwire: under the test runner, launchctl and systemctl are never run, so a test
    /// can't reach the developer's own services (whose launchd label no test's home changes).
    UnderTest,
    Io(io::Error),
}

/// What [`ServiceError::UnderTest`] says.
pub const UNDER_TEST: &str = "moa won't register a service under the test runner";

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NixStore => write!(
                f,
                "that moa is a Nix store path that changes on upgrade; run it from your \
                 profile (~/.nix-profile/bin/moa) or pass --exe"
            ),
            Self::NotAbsolute(p) => write!(f, "--exe must be a full path, not {}", p.display()),
            Self::NotAllowed(e) | Self::LogDir(e) => write!(f, "{e}"),
            Self::UnderTest => f.write_str(UNDER_TEST),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ServiceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotAllowed(e) | Self::LogDir(e) => Some(e),
            Self::Io(e) => Some(e),
            Self::NixStore | Self::NotAbsolute(_) | Self::UnderTest => None,
        }
    }
}

impl From<io::Error> for ServiceError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceOutcome {
    pub file: PathBuf,
    pub registered: bool,
    pub message: String,
}

/// The launchd label of a brain's service.
pub fn label(brain: &str) -> String {
    format!("moa.daemon.{brain}")
}

fn unit_name(brain: &str) -> String {
    format!("moa-{brain}.service")
}

/// The moa to register: `given`, else the profile's link (`~/.nix-profile/bin/moa`, not
/// resolved, so an upgrade is picked up), else this program. Never a Nix store path.
pub fn stable_exe(given: Option<&Path>, home: &Path) -> Result<PathBuf, ServiceError> {
    let exe = match given {
        Some(p) if p.is_absolute() => lexical(p),
        Some(p) => return Err(ServiceError::NotAbsolute(p.to_path_buf())),
        None => {
            let profile = home.join(".nix-profile/bin/moa");
            if fs::metadata(&profile).is_ok() {
                profile
            } else {
                std::env::current_exe()?
            }
        }
    };
    if exe.starts_with("/nix/store") {
        return Err(ServiceError::NixStore);
    }
    Ok(exe)
}

/// `p` with `.` and `..` folded away by name alone: a link is never followed, so the
/// profile's stays unresolved.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The launchd job. `path_env`, the installer's `PATH` (L10), is the daemon's: launchd's own
/// has neither tmux nor the agents. An empty one is left out, for launchd's.
pub fn launchd_plist(exe: &Path, brain: &str, paths: &Paths, path_env: &OsStr) -> String {
    let s = |v: &str| format!("<string>{}</string>", xml(v));
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str("<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" ");
    out.push_str("\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n");
    out.push_str("<plist version=\"1.0\">\n<dict>\n");
    out.push_str(&format!("\t<key>Label</key>\n\t{}\n", s(&label(brain))));
    out.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
    for a in [&*exe.to_string_lossy(), "daemon", "--brain", brain] {
        out.push_str(&format!("\t\t{}\n", s(a)));
    }
    out.push_str("\t</array>\n");
    if !path_env.is_empty() {
        out.push_str("\t<key>EnvironmentVariables</key>\n\t<dict>\n");
        let path = s(&path_env.to_string_lossy());
        out.push_str(&format!("\t\t<key>PATH</key>\n\t\t{path}\n"));
        out.push_str("\t</dict>\n");
    }
    out.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
    out.push_str("\t<key>KeepAlive</key>\n\t<dict>\n");
    out.push_str("\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n");
    out.push_str("\t<key>ProcessType</key>\n\t<string>Adaptive</string>\n");
    let err = paths.stderr_log(brain);
    out.push_str(&format!(
        "\t<key>StandardErrorPath</key>\n\t{}\n",
        s(&err.to_string_lossy())
    ));
    out.push_str("</dict>\n</plist>\n");
    out
}

/// A systemd `ExecStart` word in quotes: `"` and `\` escaped, `%` and `$` doubled (systemd
/// expands both, even inside quotes).
fn systemd_quote(s: &str) -> String {
    quoted(s, true)
}

/// `s` in quotes for systemd: `"` and `\` escaped and `%` doubled; `$` too when `dollars`
/// (`ExecStart` expands variables, `Environment=` doesn't).
fn quoted(s: &str, dollars: bool) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("%%"),
            '$' if dollars => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The systemd user unit. `path_env` as for [`launchd_plist`], in one quoted
/// `Environment=` assignment.
pub fn systemd_unit(exe: &Path, brain: &str, _paths: &Paths, path_env: &OsStr) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "[Unit]\nDescription=moa daemon for the {brain} brain\n\n"
    ));
    out.push_str("[Service]\n");
    out.push_str(&format!(
        "ExecStart={} daemon --brain {brain}\n",
        systemd_quote(&exe.to_string_lossy())
    ));
    if !path_env.is_empty() {
        let path = format!("PATH={}", path_env.to_string_lossy());
        out.push_str(&format!("Environment={}\n", quoted(&path, false)));
    }
    out.push_str("Restart=on-failure\n\n[Install]\nWantedBy=default.target\n");
    out
}

/// One command to run, and whether its failure matters.
#[derive(Debug, PartialEq, Eq)]
struct Step {
    args: Vec<String>,
    /// Whether its failure, or its not being found at all, is let pass.
    ignore_failure: bool,
    /// How many times to try it (a failure is only final after the last).
    tries: u32,
    /// When it ran and failed, it still counts as done if this command fails as well:
    /// `launchctl print` of the job, which fails once nothing of it is loaded.
    done_if_fails: Option<Vec<String>>,
}

/// `launchctl bootstrap` right after a `bootout` can fail while the old job tears down.
const BOOTSTRAP_TRIES: u32 = 5;
const RETRY_DELAY: Duration = Duration::from_millis(200);

fn step(args: &[&str], ignore_failure: bool) -> Step {
    Step {
        args: args.iter().map(|a| a.to_string()).collect(),
        ignore_failure,
        tries: 1,
        done_if_fails: None,
    }
}

fn install_steps(mac: bool, uid: u32, brain: &str, file: &Path) -> Vec<Step> {
    if mac {
        let target = format!("gui/{uid}/{}", label(brain));
        let domain = format!("gui/{uid}");
        let file = file.to_string_lossy();
        vec![
            step(&["launchctl", "bootout", &target], true),
            Step {
                tries: BOOTSTRAP_TRIES,
                ..step(&["launchctl", "bootstrap", &domain, &file], false)
            },
        ]
    } else {
        let unit = unit_name(brain);
        vec![
            step(&["systemctl", "--user", "daemon-reload"], false),
            step(&["systemctl", "--user", "enable", "--now", &unit], false),
        ]
    }
}

/// What to run to register: nothing when the file was already as wanted, unless `start`.
/// An `existed` file that changed is enabled and restarted under systemd, one start:
/// `enable --now` would leave a running unit as it is. (launchd's `bootout` and `bootstrap`
/// already restart it.) `start` (`moa switch`) starts the daemon even when the file was as
/// wanted: a service whose flag went missing exited 1 at each start (Ruling U), and systemd
/// may have given up on it. So systemd's restart is preceded by a `reset-failed`, whose own
/// failure (a unit that isn't failed, or isn't loaded yet) is let pass.
fn install_plan(
    same: bool,
    existed: bool,
    start: bool,
    mac: bool,
    uid: u32,
    brain: &str,
    file: &Path,
) -> Vec<Step> {
    if same && !start {
        return Vec::new();
    }
    if (existed || same) && !mac {
        let unit = unit_name(brain);
        return vec![
            step(&["systemctl", "--user", "daemon-reload"], false),
            step(&["systemctl", "--user", "enable", &unit], false),
            step(&["systemctl", "--user", "reset-failed", &unit], true),
            step(&["systemctl", "--user", "restart", &unit], false),
        ];
    }
    install_steps(mac, uid, brain, file)
}

/// What to run when a registration failed, so what was there before runs again: before the
/// file is put back as it was (or a new one removed), and after. Their failures don't hide
/// the registration's.
/// - systemd, a new unit: `disable --now` takes off the wants link `enable --now` may have
///   left and stops a unit it started that is failing (`Restart=on-failure`), then a reload
///   forgets the unit.
/// - systemd, a changed unit: a reload reads the old file again, and a restart runs the old
///   daemon.
/// - launchd, a changed job: `bootout` already stopped the old one, so the old file is
///   bootstrapped again, with the install's retries (the old job may still be going away).
///   A new job's failed bootstrap loaded nothing.
fn rollback_steps(
    existed: bool,
    mac: bool,
    uid: u32,
    brain: &str,
    file: &Path,
) -> (Vec<Step>, Vec<Step>) {
    let unit = unit_name(brain);
    match (mac, existed) {
        (true, false) => (vec![], vec![]),
        (true, true) => {
            let domain = format!("gui/{uid}");
            let file = file.to_string_lossy();
            let bootstrap = Step {
                tries: BOOTSTRAP_TRIES,
                ..step(&["launchctl", "bootstrap", &domain, &file], true)
            };
            (vec![], vec![bootstrap])
        }
        (false, false) => (
            vec![step(
                &["systemctl", "--user", "disable", "--now", &unit],
                true,
            )],
            vec![step(&["systemctl", "--user", "daemon-reload"], true)],
        ),
        (false, true) => (
            vec![],
            vec![
                step(&["systemctl", "--user", "daemon-reload"], true),
                step(&["systemctl", "--user", "restart", &unit], true),
            ],
        ),
    }
}

/// What to run to unregister: before the file is removed, which must work, and after.
/// launchd's `bootout` fails when nothing is loaded, so then the job must be gone
/// (`launchctl print` fails too). systemd reloads once the file is gone, so it forgets the
/// unit.
fn uninstall_steps(mac: bool, uid: u32, brain: &str) -> (Vec<Step>, Vec<Step>) {
    if mac {
        let target = format!("gui/{uid}/{}", label(brain));
        let bootout = Step {
            done_if_fails: Some(vec!["launchctl".into(), "print".into(), target.clone()]),
            ..step(&["launchctl", "bootout", &target], false)
        };
        (vec![bootout], vec![])
    } else {
        let unit = unit_name(brain);
        (
            vec![step(
                &["systemctl", "--user", "disable", "--now", &unit],
                false,
            )],
            vec![step(&["systemctl", "--user", "daemon-reload"], false)],
        )
    }
}

/// Runs `steps` in order; the first failure that matters is the error. Under the test
/// runner nothing is run at all ([`ServiceError::UnderTest`]).
fn run_steps(steps: &[Step]) -> Result<(), ServiceError> {
    if !steps.is_empty() && under_test() {
        return Err(ServiceError::UnderTest);
    }
    run_each(steps)
}

/// [`run_steps`] without the tripwire: tests run it on stubs of their own.
///
/// A step whose failure may be let pass (`ignore_failure`, or `done_if_fails`) runs with its
/// output kept, never shown: `launchctl bootout` of a job that isn't loaded says
/// `Boot-out failed: 3: No such process`, which is no news. What a failure let pass said
/// goes to the log at debug level; a kept step whose failure does matter says it in the
/// error. A step whose failure always matters shows its output as it runs.
fn run_each(steps: &[Step]) -> Result<(), ServiceError> {
    for s in steps {
        let name = s.args[..s.args.len().min(3)].join(" ");
        let quiet = s.ignore_failure || s.done_if_fails.is_some();
        let mut last = None;
        for attempt in 0..s.tries.max(1) {
            if attempt > 0 {
                std::thread::sleep(RETRY_DELAY);
            }
            match run(&s.args, quiet) {
                Ok(ran) if ran.status.success() => {
                    last = None;
                    break;
                }
                Ok(ran) => {
                    let gone = |c: &Vec<String>| run(c, true).is_ok_and(|r| !r.status.success());
                    if s.done_if_fails.as_ref().is_some_and(gone) {
                        tracing::debug!(
                            "{name} failed, as it does once the job is gone: {}",
                            ran.said
                        );
                        last = None;
                        break;
                    }
                    let said = match ran.said.is_empty() {
                        true => String::new(),
                        false => format!(": {}", ran.said),
                    };
                    last = Some(io::Error::other(format!(
                        "{name} failed ({}){said}",
                        ran.status
                    )));
                }
                Err(e) => last = Some(io::Error::new(e.kind(), format!("{name}: {e}"))),
            }
        }
        if let Some(e) = last {
            if !s.ignore_failure {
                return Err(e.into());
            }
            tracing::debug!("let pass: {e}");
        }
    }
    Ok(())
}

/// How a step's command ran: its exit, and, when its output was kept, what it said (both
/// outputs, trimmed, on one line).
struct Ran {
    status: ExitStatus,
    said: String,
}

/// Runs `args`, found on `PATH` as `Command` finds it: how it exited, or why it couldn't be
/// run. `quiet` keeps its output (and gives it no input) instead of passing this terminal's
/// on.
fn run(args: &[String], quiet: bool) -> io::Result<Ran> {
    let mut cmd = Command::new(&args[0]);
    cmd.args(&args[1..]);
    if !quiet {
        let status = Spawner.spawn(&mut cmd)?.wait()?;
        return Ok(Ran {
            status,
            said: String::new(),
        });
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = Spawner.spawn(&mut cmd)?.wait_with_output()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let said = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    Ok(Ran {
        status: out.status,
        said,
    })
}

fn service_file(paths: &Paths, brain: &str, mac: bool) -> PathBuf {
    if mac {
        paths
            .launch_agents_dir()
            .join(format!("{}.plist", label(brain)))
    } else {
        paths.systemd_user_dir().join(unit_name(brain))
    }
}

/// Writes `text` to `file` through a temp file in the same folder, mode 0644.
fn write_atomic(file: &Path, text: &str) -> io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.tmp{}", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.set_permissions(fs::Permissions::from_mode(0o644))?;
        f.sync_all()?;
        fs::rename(&tmp, file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn manager(mac: bool) -> &'static str {
    if mac { "launchd" } else { "systemd" }
}

/// Writes the brain's service file and registers it (only for the real home), with the
/// installer's `PATH` in it (L10).
pub fn install(paths: &Paths, brain: &str, exe: &Path) -> Result<ServiceOutcome, ServiceError> {
    install_with(paths, brain, exe, false)
}

/// [`install`], and the daemon started through the service manager even when its file was
/// already as wanted (`moa switch`'s step 6): systemd's unit is reset from a failed state
/// and restarted, launchd's job registered again. On launchd that restarts a daemon that is
/// running; the switch runs it when none is.
pub fn install_and_start(
    paths: &Paths,
    brain: &str,
    exe: &Path,
) -> Result<ServiceOutcome, ServiceError> {
    install_with(paths, brain, exe, true)
}

fn install_with(
    paths: &Paths,
    brain: &str,
    exe: &Path,
    start: bool,
) -> Result<ServiceOutcome, ServiceError> {
    paths.check_live().map_err(ServiceError::NotAllowed)?;
    // launchd opens the daemon's stderr log before it starts it, and fails without its folder.
    ensure_private_dir(&paths.log_dir()).map_err(ServiceError::LogDir)?;
    let mac = cfg!(target_os = "macos");
    let file = service_file(paths, brain, mac);
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    let text = if mac {
        launchd_plist(exe, brain, paths, &path_env)
    } else {
        systemd_unit(exe, brain, paths, &path_env)
    };
    let old = fs::read_to_string(&file).ok();
    let same = old.as_deref() == Some(text.as_str());
    if !same {
        write_atomic(&file, &text)?;
    }
    if same && !start {
        // Nothing changed, so nothing is restarted or re-registered.
        return Ok(ServiceOutcome {
            message: format!("already installed: {}", file.display()),
            file,
            registered: false,
        });
    }
    if paths.is_sandboxed() {
        let did = if same { "kept" } else { "wrote" };
        let message = format!(
            "sandbox: {did} {}; not registered with {}",
            file.display(),
            manager(mac)
        );
        return Ok(ServiceOutcome {
            file,
            registered: false,
            message,
        });
    }
    let uid = sys::current_uid();
    let plan = install_plan(same, old.is_some(), start, mac, uid, brain, &file);
    if let Err(e) = run_steps(&plan) {
        // Put the file back as it was, so running install again registers it rather than
        // finding it unchanged and saying "already installed", and what ran before runs
        // again.
        let (before, after) = rollback_steps(old.is_some(), mac, uid, brain, &file);
        let _ = run_steps(&before);
        let _ = match &old {
            Some(old) => write_atomic(&file, old),
            None => fs::remove_file(&file),
        };
        let _ = run_steps(&after);
        return Err(e);
    }
    let message = format!(
        "installed: {}; registered with {}",
        file.display(),
        manager(mac)
    );
    Ok(ServiceOutcome {
        file,
        registered: true,
        message,
    })
}

/// Unregisters the brain's service (only for the real home) and removes its file. Unlike
/// [`install`], it needs no switch flag (L8): removing a registration is always safe, and a
/// service whose flag went missing must still come off.
pub fn uninstall(paths: &Paths, brain: &str) -> Result<ServiceOutcome, ServiceError> {
    let mac = cfg!(target_os = "macos");
    uninstall_with(paths, brain, mac, sys::current_uid(), &run_steps)
}

/// [`uninstall`], with `run` to run the manager's commands. The file is removed only once
/// unregistering worked: a file removed while the manager still holds its job would leave a
/// registration no moa command can take off (another uninstall finds "not installed"). So
/// a manager that fails, or can't be found, fails the uninstall, which can then be run again.
fn uninstall_with(
    paths: &Paths,
    brain: &str,
    mac: bool,
    uid: u32,
    run: &dyn Fn(&[Step]) -> Result<(), ServiceError>,
) -> Result<ServiceOutcome, ServiceError> {
    let file = service_file(paths, brain, mac);
    if !file.exists() {
        return Ok(ServiceOutcome {
            file,
            registered: false,
            message: "not installed".into(),
        });
    }
    let real = !paths.is_sandboxed();
    let (before, after) = if real {
        uninstall_steps(mac, uid, brain)
    } else {
        (Vec::new(), Vec::new())
    };
    run(&before)?;
    fs::remove_file(&file)?;
    // The unit is already disabled and its file gone: a failed reload only leaves systemd
    // remembering it until its next one, so it doesn't fail the uninstall (which, run
    // again, would find nothing to remove).
    let reload = run(&after).err();
    let message = if real {
        let note = reload.map_or_else(String::new, |e| format!(" ({e})"));
        format!(
            "removed {}; unregistered from {}{note}",
            file.display(),
            manager(mac)
        )
    } else {
        format!(
            "sandbox: removed {}; nothing to unregister from {}",
            file.display(),
            manager(mac)
        )
    };
    Ok(ServiceOutcome {
        file,
        registered: false,
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registration_command_lines() {
        let f = Path::new("/h/Library/LaunchAgents/moa.daemon.work.plist");
        assert_eq!(
            install_steps(true, 501, "work", f),
            vec![
                step(&["launchctl", "bootout", "gui/501/moa.daemon.work"], true),
                Step {
                    tries: BOOTSTRAP_TRIES,
                    ..step(
                        &["launchctl", "bootstrap", "gui/501", &f.to_string_lossy()],
                        false
                    )
                },
            ]
        );
        assert_eq!(
            install_steps(false, 501, "work", f),
            vec![
                step(&["systemctl", "--user", "daemon-reload"], false),
                step(
                    &["systemctl", "--user", "enable", "--now", "moa-work.service"],
                    false
                ),
            ]
        );
        // Unchanged content: nothing to run at all. A changed file retries the bootstrap.
        for existed in [false, true] {
            assert!(install_plan(true, existed, false, true, 501, "work", f).is_empty());
            assert!(install_plan(true, existed, false, false, 501, "work", f).is_empty());
            let plan = install_plan(false, existed, false, true, 501, "work", f);
            assert_eq!(plan, install_steps(true, 501, "work", f));
            assert_eq!(plan[0].tries, 1);
            assert_eq!(plan[1].tries, BOOTSTRAP_TRIES);
        }
        assert_eq!(BOOTSTRAP_TRIES, 5);
        assert_eq!(RETRY_DELAY, Duration::from_millis(200));
        // systemd: a new file is enabled and started; a changed one is enabled and restarted,
        // one start, since `enable --now` leaves a running unit as it is.
        assert_eq!(
            install_plan(false, false, false, false, 501, "work", f),
            install_steps(false, 501, "work", f)
        );
        // A unit that kept failing (its flag was missing, Ruling U) may sit in systemd's
        // failed state: `reset-failed` before the restart, its own failure let pass.
        let restart = vec![
            step(&["systemctl", "--user", "daemon-reload"], false),
            step(
                &["systemctl", "--user", "enable", "moa-work.service"],
                false,
            ),
            step(
                &["systemctl", "--user", "reset-failed", "moa-work.service"],
                true,
            ),
            step(
                &["systemctl", "--user", "restart", "moa-work.service"],
                false,
            ),
        ];
        assert_eq!(
            install_plan(false, true, false, false, 501, "work", f),
            restart
        );
        // `moa switch` starts the daemon even when the file was already as wanted: systemd
        // restarts the unit, launchd registers the job again (bootout, bootstrap), which
        // restarts a running daemon too. A changed or new file is as for an install.
        for existed in [false, true] {
            assert_eq!(
                install_plan(true, existed, true, false, 501, "work", f),
                restart
            );
            assert_eq!(
                install_plan(true, existed, true, true, 501, "work", f),
                install_steps(true, 501, "work", f)
            );
            assert_eq!(
                install_plan(false, existed, true, true, 501, "work", f),
                install_steps(true, 501, "work", f)
            );
        }
        assert_eq!(
            install_plan(false, true, true, false, 501, "work", f),
            restart
        );
        assert_eq!(
            install_plan(false, false, true, false, 501, "work", f),
            install_steps(false, 501, "work", f)
        );
        // A failed registration: what runs before the file is put back (or a new one
        // removed), and after, so what ran before runs again. None of it can fail the
        // install: the failure said is the registration's.
        let rollback = |existed, mac| rollback_steps(existed, mac, 501, "work", f);
        assert_eq!(rollback(false, true), (vec![], vec![]));
        assert_eq!(
            rollback(true, true),
            (
                vec![],
                vec![Step {
                    tries: BOOTSTRAP_TRIES,
                    ..step(
                        &["launchctl", "bootstrap", "gui/501", &f.to_string_lossy()],
                        true
                    )
                }]
            )
        );
        // A new unit's wants link goes and a unit it started stops, then systemd forgets it.
        assert_eq!(
            rollback(false, false),
            (
                vec![step(
                    &[
                        "systemctl",
                        "--user",
                        "disable",
                        "--now",
                        "moa-work.service"
                    ],
                    true
                )],
                vec![step(&["systemctl", "--user", "daemon-reload"], true)]
            )
        );
        // A changed unit: the old file is read again and its daemon runs.
        assert_eq!(
            rollback(true, false),
            (
                vec![],
                vec![
                    step(&["systemctl", "--user", "daemon-reload"], true),
                    step(
                        &["systemctl", "--user", "restart", "moa-work.service"],
                        true
                    ),
                ]
            )
        );
        // Before the file is removed, which must work, and after. A `bootout` that fails
        // still counts when the job is gone (`print` fails too): nothing was loaded.
        assert_eq!(
            uninstall_steps(true, 501, "work"),
            (
                vec![Step {
                    done_if_fails: Some(vec![
                        "launchctl".into(),
                        "print".into(),
                        "gui/501/moa.daemon.work".into()
                    ]),
                    ..step(&["launchctl", "bootout", "gui/501/moa.daemon.work"], false)
                }],
                vec![]
            )
        );
        assert_eq!(
            uninstall_steps(false, 501, "work"),
            (
                vec![step(
                    &[
                        "systemctl",
                        "--user",
                        "disable",
                        "--now",
                        "moa-work.service"
                    ],
                    false
                )],
                vec![step(&["systemctl", "--user", "daemon-reload"], false)]
            )
        );
        // Every command is a bare name, found on PATH.
        let mut all = Vec::new();
        for mac in [true, false] {
            for (same, existed) in [(false, false), (false, true), (true, true)] {
                for start in [false, true] {
                    all.extend(install_plan(same, existed, start, mac, 501, "work", f));
                }
            }
            let (before, after) = uninstall_steps(mac, 501, "work");
            all.extend(before);
            all.extend(after);
            for existed in [false, true] {
                let (before, after) = rollback_steps(existed, mac, 501, "work", f);
                all.extend(before);
                all.extend(after);
            }
        }
        for args in all
            .iter()
            .flat_map(|s| [Some(&s.args), s.done_if_fails.as_ref()])
        {
            let Some(args) = args else { continue };
            assert!(
                ["launchctl", "systemctl"].contains(&args[0].as_str()),
                "{args:?}"
            );
        }
    }

    /// L8's tripwire for services: under the test runner no command is run at all, whatever
    /// it is and whatever `PATH` holds.
    #[test]
    fn nothing_is_run_under_the_test_runner() {
        assert!(
            std::env::var_os("NEXTEST").is_some(),
            "run with cargo nextest"
        );
        let missing = "/nonexistent/moa-no-such-program";
        let e = run_steps(&[step(&[missing], false)]).unwrap_err();
        assert!(matches!(e, ServiceError::UnderTest), "{e}");
        assert_eq!(e.to_string(), UNDER_TEST);
        assert!(run_steps(&[]).is_ok());
    }

    /// The real home's uninstall, with `run` standing in for the manager.
    fn uninstall_at(
        mac: bool,
        run: &dyn Fn(&[Step]) -> Result<(), ServiceError>,
    ) -> (
        PathBuf,
        Result<ServiceOutcome, ServiceError>,
        tempfile::TempDir,
    ) {
        let home = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let paths = Paths::from_vars(None, Some(home.path().into()), 1000).unwrap();
        assert!(!paths.is_sandboxed());
        let file = service_file(&paths, "work", mac);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "installed\n").unwrap();
        let out = uninstall_with(&paths, "work", mac, 501, run);
        (file, out, home)
    }

    /// A manager that won't let go of the job, or can't be found, keeps the file, so another
    /// uninstall can take the registration off.
    #[test]
    fn an_uninstall_that_cant_unregister_keeps_the_file() {
        for mac in [true, false] {
            let refuse = |steps: &[Step]| {
                if steps.is_empty() {
                    Ok(())
                } else {
                    Err(io::Error::new(io::ErrorKind::NotFound, "not found").into())
                }
            };
            let (file, out, _home) = uninstall_at(mac, &refuse);
            assert_eq!(out.unwrap_err().to_string(), "not found", "mac {mac}");
            assert!(file.exists(), "mac {mac}");

            let (before, after) = uninstall_steps(mac, 501, "work");
            let ran = std::cell::RefCell::new(Vec::new());
            let ok = |steps: &[Step]| {
                ran.borrow_mut()
                    .extend(steps.iter().map(|s| s.args.clone()));
                Ok(())
            };
            let (file, out, _home) = uninstall_at(mac, &ok);
            let out = out.unwrap();
            assert!(!file.exists(), "mac {mac}");
            let manager = if mac { "launchd" } else { "systemd" };
            assert_eq!(
                out.message,
                format!("removed {}; unregistered from {manager}", file.display())
            );
            let want: Vec<_> = before
                .iter()
                .chain(&after)
                .map(|s| s.args.clone())
                .collect();
            assert_eq!(*ran.borrow(), want, "mac {mac}");
        }
    }

    /// Runs `f` with this process's stdout and stderr going to a file, and returns what was
    /// written there, by `f` and the commands it ran. nextest runs each test in a process of
    /// its own, so nothing else writes meanwhile.
    #[allow(unsafe_code)]
    fn said_while(dir: &Path, f: impl FnOnce()) -> String {
        use std::os::fd::AsRawFd;
        let file = dir.join("said");
        let out = fs::File::create(&file).unwrap();
        // SAFETY: plain descriptor calls on this process's own stdout and stderr.
        let saved = unsafe { [libc::dup(1), libc::dup(2)] };
        assert!(saved.iter().all(|&fd| fd >= 0));
        unsafe {
            libc::dup2(out.as_raw_fd(), 1);
            libc::dup2(out.as_raw_fd(), 2);
        }
        f();
        unsafe {
            libc::dup2(saved[0], 1);
            libc::dup2(saved[1], 2);
            libc::close(saved[0]);
            libc::close(saved[1]);
        }
        fs::read_to_string(&file).unwrap()
    }

    /// A stub of the manager that says what launchd says to a `bootout` of a job that isn't
    /// loaded, on both its outputs, and fails.
    fn loud_stub(dir: &Path) -> String {
        let stub = dir.join("launchctl");
        fs::write(
            &stub,
            "#!/bin/sh\necho \"Boot-out failed: 3: No such process\" >&2\necho \"$*\"\nexit 3\n",
        )
        .unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        stub.to_string_lossy().into_owned()
    }

    /// A step whose failure is let pass (`moa switch`'s `bootout` of a job that isn't loaded,
    /// a `reset-failed`, a rollback's) says nothing on the terminal; nor does the `bootout`
    /// an uninstall lets pass once the job is gone, or the `launchctl print` that tells.
    /// A step whose failure matters still shows what it said.
    #[test]
    fn a_failure_let_pass_says_nothing() {
        let dir = tempfile::Builder::new()
            .prefix("moa-steps")
            .tempdir_in("/tmp")
            .unwrap();
        let stub = loud_stub(dir.path());
        let let_pass = [step(&[&stub, "bootout", "gui/501/moa.daemon.work"], true)];
        let mut ran = None;
        let said = said_while(dir.path(), || ran = Some(run_each(&let_pass)));
        assert!(ran.unwrap().is_ok());
        assert_eq!(said, "");

        let gone = [Step {
            done_if_fails: Some(vec![stub.clone(), "print".into(), "x".into()]),
            ..step(&[&stub, "bootout", "gui/501/moa.daemon.work"], false)
        }];
        let mut ran = None;
        let said = said_while(dir.path(), || ran = Some(run_each(&gone)));
        assert!(ran.unwrap().is_ok());
        assert_eq!(said, "");

        // The job is still there (`print` works), so the failure matters: what it said is
        // in the error, not on the terminal.
        let still_there = [Step {
            done_if_fails: Some(vec!["true".into()]),
            ..step(&[&stub, "bootout", "gui/501/moa.daemon.work"], false)
        }];
        let mut ran = None;
        let said = said_while(dir.path(), || ran = Some(run_each(&still_there)));
        let e = ran.unwrap().unwrap_err().to_string();
        assert!(e.contains("Boot-out failed: 3: No such process"), "{e}");
        assert_eq!(said, "");

        // The check sees what a command says: one whose failure matters is still heard.
        let matters = [step(&[&stub, "bootstrap", "gui/501"], false)];
        let mut ran = None;
        let said = said_while(dir.path(), || ran = Some(run_each(&matters)));
        assert!(ran.unwrap().is_err());
        assert!(said.contains("Boot-out failed"), "{said}");
    }
}
