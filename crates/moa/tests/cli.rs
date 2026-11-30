use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

mod common;

use assert_cmd::Command;
use moa_testkit::{TempBrain, Terminal, wait_for};

use common::{build_of, panels_on};

const MOA: &str = env!("CARGO_BIN_EXE_moa");

#[test]
fn version_prints_name_and_version() {
    Command::cargo_bin("moa")
        .unwrap()
        .arg("--version")
        .assert()
        .success()
        .stdout("moa 0.1.0\n");
}

const NOT_SWITCHED_OVER: &str =
    "moa isn't switched over on this machine yet; moa switch does it, or try moa --sandbox\n";

/// `moa` with `args`, run with `HOME` the root and no `MOA_ROOT`: the real home, as moa sees
/// it. Only ever the front door without the flag, or a command that starts nothing.
fn moa_at_home(tb: &TempBrain, args: &[&str], extra: &[(&str, &str)]) -> std::process::Output {
    Command::cargo_bin("moa")
        .unwrap()
        .args(args)
        .env_clear()
        .env("HOME", tb.root())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("SHELL", "/bin/sh")
        .envs(extra.iter().copied())
        .current_dir(tb.root())
        .output()
        .unwrap()
}

/// What is under the root's `.local/state`, as relative paths.
fn state_files(tb: &TempBrain) -> Vec<String> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            out.push(p.strip_prefix(base).unwrap().display().to_string());
            if p.is_dir() {
                walk(&p, base, out);
            }
        }
    }
    let state = tb.root().join(".local/state");
    let mut out = vec![];
    walk(&state, &state, &mut out);
    out.sort();
    out
}

/// L8: the real home opens only once the switch flag exists. Without it the front door and
/// every command refuse, and start nothing; with it a command finds no moa running (and
/// none is started, since `status` never starts one).
#[test]
fn the_real_home_waits_for_the_flag() {
    let tb = TempBrain::new(Some("[brains.default]\n"));
    for args in [&[][..], &["status"]] {
        let o = moa_at_home(&tb, args, &[]);
        assert_eq!(o.status.code(), Some(1), "{args:?}: {o:?}");
        assert_eq!(String::from_utf8_lossy(&o.stdout), "", "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&o.stderr),
            NOT_SWITCHED_OVER,
            "{args:?}"
        );
        // No daemon (no socket, no lock), no log and no terminal server under the root.
        assert_eq!(state_files(&tb), Vec::<String>::new(), "{args:?}");
    }

    let flag = tb.root().join(".local/state/moa/v1-live");
    std::fs::create_dir_all(flag.parent().unwrap()).unwrap();
    std::fs::write(&flag, format!("{MOA}\n")).unwrap();
    let o = moa_at_home(&tb, &["status"], &[]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "the default brain's moa isn't running\n"
    );
    assert_eq!(state_files(&tb), ["moa", "moa/v1-live"]);
}

/// L8: `MOA_REAL_HOME=1`, the old way in, means nothing now: only the flag opens the home.
#[test]
fn moa_real_home_1_means_nothing_now() {
    let tb = TempBrain::new(Some("[brains.default]\n"));
    for args in [&[][..], &["status"]] {
        let o = moa_at_home(&tb, args, &[("MOA_REAL_HOME", "1")]);
        assert_eq!(o.status.code(), Some(1), "{args:?}: {o:?}");
        assert_eq!(
            String::from_utf8_lossy(&o.stderr),
            NOT_SWITCHED_OVER,
            "{args:?}"
        );
    }
    assert_eq!(state_files(&tb), Vec::<String>::new());
}

/// V15: `moa panel` takes the views it draws, by name.
#[test]
fn moa_panel_names_the_views_it_knows() {
    let tb = TempBrain::new(None);
    Command::cargo_bin("moa")
        .unwrap()
        .args(["panel", "nope"])
        .env_clear()
        .envs(tb.env())
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            "moa panel: no view called nope; views: tree, plan, status, today, projects, \
             activity, picture\n",
        );
    assert!(!tb.root().join(".local").exists(), "nothing started");
}

/// V15, L8: without the switch flag `moa panel` refuses the real home as every verb does,
/// before it needs anything on `PATH` or touches the terminal.
#[test]
fn moa_panel_refuses_without_the_flag() {
    let tb = TempBrain::new(None);
    let empty = tb.root().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    for args in [&["panel"][..], &["panel", "tree"]] {
        Command::cargo_bin("moa")
            .unwrap()
            .args(args)
            .env_clear()
            .env("HOME", tb.root())
            .env("PATH", &empty)
            .assert()
            .code(1)
            .stdout("")
            .stderr(NOT_SWITCHED_OVER);
    }
    assert!(!tb.root().join(".local").exists(), "nothing started");
}

/// `moa status --json`'s pid, run as `exe`.
fn daemon_pid(tb: &TempBrain, exe: &Path) -> u64 {
    let out = std::process::Command::new(exe)
        .args(["status", "--json"])
        .env_clear()
        .envs(tb.env())
        .env("MOA_BRAIN", "default")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    v["pid"].as_u64().expect("a pid")
}

/// V13, §6.15, Review Focus 4: a panel that finds another build's daemon follows it into
/// the daemon's own program, in its own terminal, and leaves the daemon running: restarting
/// a daemon other panels use isn't a panel's call.
#[test]
fn a_different_build_is_followed_not_restarted() {
    let tb = TempBrain::new(None);
    // The same binary at another path is another build.
    let other = tb.root().join("moa-other");
    std::fs::copy(MOA, &other).unwrap();
    moa_testkit::first_run(&other, &["build-id"]);
    let started = std::process::Command::new(&other)
        .args(["ls"])
        .env_clear()
        .envs(tb.env())
        .env("MOA_BRAIN", "default")
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let pid = daemon_pid(&tb, &other);

    let args: Vec<OsString> = ["panel", "tree", "--brain", "default"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let term = Terminal::spawn(Path::new(MOA), &args, &tb.env(), 100, 20).unwrap();
    let log = tb.paths().log_dir().join("panel.log");
    let theirs = build_of(&tb, &other);
    let line = format!(
        "panel tree in -: followed {} → {theirs}",
        build_of(&tb, Path::new(MOA))
    );
    let followed = wait_for(Duration::from_secs(10), || {
        let written = std::fs::read_to_string(&log).unwrap_or_default();
        written.contains(&line).then_some(())
    });
    assert!(
        followed.is_some(),
        "{}\n{}",
        std::fs::read_to_string(&log).unwrap_or_default(),
        term.tail(400)
    );
    // Linked to the daemon on its build: only a panel whose hello matched has a row.
    let linked = wait_for(Duration::from_secs(10), || {
        let rows = panels_on(&tb, &theirs);
        rows.iter()
            .any(|r| r["view"] == "tree" && r["pane"].is_null())
            .then_some(())
    });
    assert!(linked.is_some(), "{}", term.tail(400));
    assert!(
        term.wait_for_text("▤ sessions", Duration::from_secs(10)),
        "{}",
        term.tail(400)
    );
    assert!(
        !term.tail(4000).contains("from another build"),
        "{}",
        term.tail(400)
    );
    assert_eq!(
        daemon_pid(&tb, Path::new(MOA)),
        pid,
        "the daemon kept running"
    );
}

/// `exe args…` against `tb`'s default brain; it must succeed.
fn ok(tb: &TempBrain, exe: &Path, args: &[&str]) {
    let out = std::process::Command::new(exe)
        .args(args)
        .env_clear()
        .envs(tb.env())
        .env("MOA_BRAIN", "default")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

/// The loop end to end: a panel draws its brain, says so when moa stops, comes back when it
/// runs again (V13), and Ctrl-c gives the terminal back.
#[test]
fn a_panel_follows_its_brain_and_gives_the_terminal_back() {
    let tb = TempBrain::new(None);
    tb.adopt_typical("default");
    let moa = Path::new(MOA);
    let args: Vec<OsString> = ["panel", "tree", "--brain", "default"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let term = Terminal::spawn(moa, &args, &tb.env(), 120, 30).unwrap();
    let shows = |text: &str| {
        assert!(
            term.wait_for_text(text, Duration::from_secs(10)),
            "{text:?} isn't shown: {}",
            term.tail(600)
        );
    };
    // The first connect started the daemon, and the tree shows its sessions.
    shows("Wire up the dimmer");

    term.mark();
    ok(&tb, moa, &["shutdown"]);
    shows("moa isn't running; trying again…");
    term.mark();
    ok(&tb, moa, &["ls"]);
    // Back: the footer shows the tree's hints again.
    shows("⏎/click open");

    term.mark();
    term.press(b"\x03");
    shows(moa_tui::run::RESTORE);
}

/// A caller can hold a pipe it never meant to pass on (a shell's `$(…)`, or a pipe another
/// thread made while this one spawned: macOS sets close-on-exec only after the pipe exists).
/// The daemon it autostarts closes it, so whoever reads the pipe sees its end once the
/// caller is gone, while the daemon runs on.
#[test]
fn an_autostarted_daemon_holds_no_pipe_of_its_caller() {
    let tb = TempBrain::new(None);
    let (mut read, write) = std::io::pipe().unwrap();
    // The caller gets the write end at 7, open across its exec (the redirection is the
    // shell's, on the exec itself), and nothing on its stdin.
    let caller = std::process::Command::new("/bin/sh")
        .args(["-c", r#"exec "$0" "$@" 7>&0 0</dev/null"#, MOA, "ls"])
        .env_clear()
        .envs(tb.env())
        .env("MOA_BRAIN", "default")
        .stdin(std::process::Stdio::from(write))
        .output()
        .unwrap();
    assert!(caller.status.success(), "{caller:?}");
    // Taken now, from the daemon the caller started: a later `status` could start another.
    let pid = u32::try_from(daemon_pid(&tb, Path::new(MOA))).unwrap();
    // The command, and with it this process's copy of the write end, is gone.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut rest = Vec::new();
        let _ = tx.send(std::io::Read::read_to_end(&mut read, &mut rest).map(|_| ()));
    });
    let ended = wait_for(Duration::from_secs(10), || rx.try_recv().ok());
    assert!(
        matches!(ended, Some(Ok(()))),
        "the pipe never ended: {ended:?}"
    );
    // That same daemon still runs: the end came from the caller's exit, not the daemon's.
    assert!(moa_platform::pid_alive(pid), "the daemon {pid} is gone");
}
