//! `moa service install|uninstall`: the real binary, only ever against a `/tmp` root, where
//! the file is written but nothing is registered.

use std::process::{Command, Output};

use moa_testkit::TempBrain;

const MOA: &str = env!("CARGO_BIN_EXE_moa");

fn moa(tb: &TempBrain, args: &[&str]) -> Output {
    Command::new(MOA)
        .args(args)
        .env_clear()
        .envs(tb.env())
        .current_dir(tb.root())
        .output()
        .unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

fn service_file(tb: &TempBrain, brain: &str) -> std::path::PathBuf {
    let paths = tb.paths();
    if cfg!(target_os = "macos") {
        paths
            .launch_agents_dir()
            .join(format!("moa.daemon.{brain}.plist"))
    } else {
        paths
            .systemd_user_dir()
            .join(format!("moa-{brain}.service"))
    }
}

#[test]
fn install_and_uninstall_a_named_brain() {
    let tb = TempBrain::new(Some("[brains.work]\nfolders = []\n"));
    let o = moa(
        &tb,
        &[
            "service",
            "install",
            "--brain",
            "work",
            "--exe",
            "/opt/moa/bin/moa",
        ],
    );
    assert!(o.status.success(), "{}", err(&o));
    let file = service_file(&tb, "work");
    assert!(file.starts_with(tb.root()));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("/opt/moa/bin/moa"));
    assert!(text.contains("work"));
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(out.contains("sandbox"), "{out}");

    let o = moa(&tb, &["service", "uninstall", "--brain", "work"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(!file.exists());
}

#[test]
fn the_brain_must_be_in_the_config() {
    let tb = TempBrain::new(None);
    let o = moa(
        &tb,
        &["service", "install", "--brain", "nope", "--exe", "/opt/moa"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        format!(
            "there's no brain named nope in {}",
            tb.paths().config_file().display()
        )
    );
}

#[test]
fn a_nix_store_exe_is_refused() {
    let tb = TempBrain::new(None);
    let o = moa(
        &tb,
        &["service", "install", "--exe", "/nix/store/abc-moa/bin/moa"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).starts_with("that moa is a Nix store path"),
        "{}",
        err(&o)
    );
}

/// `moa service install` against the root as the real home (`HOME`, no `MOA_ROOT`). Two
/// guards keep launchctl and systemctl out of reach: the runner's `NEXTEST`, passed on so
/// the service tripwire holds in the child, and `PATH` an empty folder.
fn install_at_home(tb: &TempBrain) -> Output {
    service_at_home(tb, &["install", "--exe", "/opt/moa"])
}

/// `moa service <args>` as [`install_at_home`] runs it.
fn service_at_home(tb: &TempBrain, args: &[&str]) -> Output {
    let empty = tb.root().join("empty-path");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
    let nextest = std::env::var_os("NEXTEST").expect("run the tests with cargo nextest");
    Command::new(MOA)
        .arg("service")
        .args(args)
        .env_clear()
        .env("NEXTEST", nextest)
        .env("HOME", tb.root())
        .env("PATH", &empty)
        .current_dir(tb.root())
        .output()
        .unwrap()
}

#[test]
fn without_moa_root_it_is_the_d20_line() {
    let tb = TempBrain::new(None);
    // HOME is the temp root and there is no flag, so nothing is written or spawned.
    let o = install_at_home(&tb);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "moa isn't switched over on this machine yet; moa switch does it, or try moa --sandbox"
    );
    assert!(!tb.root().join("Library").exists());
    assert!(!tb.root().join(".config/systemd").exists());
    assert!(!tb.root().join(".local").exists());
}

/// The service tripwire's line: under the test runner, launchctl and systemctl are never
/// run, so no test reaches the developer's own services.
const UNDER_TEST: &str = "moa won't register a service under the test runner";

/// D20, L8: with the flag, an install for the real home goes to the service manager, which
/// the tests never reach: the tripwire refuses before anything is run (and `PATH` is an
/// empty folder, a second guard). The file is taken back, and the log folder launchd needs
/// was made first.
#[test]
fn service_install_without_moa_root_reaches_no_manager() {
    let tb = TempBrain::new(None);
    let state = tb.root().join(".local/state/moa");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("v1-live"), "/opt/moa\n").unwrap();
    let o = install_at_home(&tb);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert_eq!(err(&o), UNDER_TEST);
    let file = if cfg!(target_os = "macos") {
        tb.root()
            .join("Library/LaunchAgents/moa.daemon.default.plist")
    } else {
        tb.root().join(".config/systemd/user/moa-default.service")
    };
    assert!(!file.exists(), "{} was left", file.display());
    assert!(state.join("logs").is_dir());
}

/// Removing a registration is always safe, so `uninstall` needs no flag: a service whose
/// flag went missing (its daemon refusing at every start) can still be taken off. Here the
/// tripwire stands for a manager that can't be reached: the file stays, so another
/// uninstall can take the registration off.
#[test]
fn uninstall_without_the_flag_keeps_the_file_it_cant_unregister() {
    let tb = TempBrain::new(None);
    let file = if cfg!(target_os = "macos") {
        tb.root()
            .join("Library/LaunchAgents/moa.daemon.default.plist")
    } else {
        tb.root().join(".config/systemd/user/moa-default.service")
    };
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "installed before the flag went\n").unwrap();
    assert!(!tb.root().join(".local/state/moa/v1-live").exists());
    let o = service_at_home(&tb, &["uninstall"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert_eq!(err(&o), UNDER_TEST);
    assert_eq!(String::from_utf8_lossy(&o.stdout), "");
    assert!(file.exists());
    assert!(!tb.root().join(".local").exists());
}
