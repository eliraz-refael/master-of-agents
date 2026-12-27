//! `moactl` and `moa <verb>`, `moa status|shutdown` and the offline tools' guard: the real
//! binary, run only against a `/tmp` root.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use moa_testkit::TempBrain;

const MOA: &str = env!("CARGO_BIN_EXE_moa");

/// A root, a folder to run from, and `moactl` linked to `moa`.
struct Rig {
    tb: TempBrain,
    cwd: PathBuf,
}

fn rig(moa_toml: Option<&str>) -> Rig {
    let tb = TempBrain::new(moa_toml);
    let cwd = tb.root().join("private/lantern");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(tb.root().join("bin")).unwrap();
    symlink(MOA, tb.root().join("bin/moactl")).unwrap();
    Rig { tb, cwd }
}

fn typical() -> Rig {
    let r = rig(None);
    r.tb.adopt_typical("default");
    r
}

impl Rig {
    fn moactl_path(&self) -> PathBuf {
        self.tb.root().join("bin/moactl")
    }

    /// `exe args…` from `cwd`, with only the testkit's environment plus `extra`.
    fn run_as(&self, exe: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
        Command::new(exe)
            .args(args)
            .env_clear()
            .envs(self.tb.env())
            .envs(extra.iter().copied())
            .current_dir(&self.cwd)
            .output()
            .unwrap()
    }

    fn moa(&self, args: &[&str]) -> Output {
        self.run_as(Path::new(MOA), args, &[])
    }

    fn moactl(&self, args: &[&str]) -> Output {
        self.run_as(&self.moactl_path(), args, &[])
    }

    fn sockets(&self) -> Vec<String> {
        let Ok(rd) = fs::read_dir(self.tb.paths().run_dir()) else {
            return vec![];
        };
        rd.flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".sock"))
            .collect()
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ok(o: &Output) {
    assert!(o.status.success(), "stdout: {}\nstderr: {}", out(o), err(o));
}

fn pid_of(status: &Output) -> u32 {
    let text = out(status);
    let after = text.split("pid ").nth(1).expect("a pid in the status");
    after
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn moactl_autostarts_and_answers() {
    let r = typical();
    let o = r.moactl(&["brief"]);
    ok(&o);
    assert!(out(&o).starts_with("# Brief ("), "{}", out(&o));
    let first = r.moa(&["status"]);
    ok(&first);
    let pid = pid_of(&first);
    ok(&r.moactl(&["task", "ls"]));
    assert_eq!(pid_of(&r.moa(&["status"])), pid);
}

#[test]
fn moa_verb_equals_moactl() {
    let r = typical();
    let a = r.moa(&["task", "ls"]);
    let b = r.moactl(&["task", "ls"]);
    ok(&a);
    ok(&b);
    assert_eq!(out(&a), out(&b));
    // The global flag may come before the verb.
    let c = r.moa(&["--json", "task", "ls"]);
    ok(&c);
    assert!(out(&c).starts_with('['), "{}", out(&c));
}

#[test]
fn racing_clients_start_one_daemon() {
    let r = rig(None);
    let moactl = r.moactl_path();
    // Output goes to files, not pipes: on macOS std sets CLOEXEC on a pipe after creating it, so a
    // racing spawn can leak a pipe end into another child (the daemon) and `.output()` never ends.
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let (exe, cwd, env) = (moactl.clone(), r.cwd.clone(), r.tb.env());
            let (so, se) = (
                r.tb.root().join(format!("race{i}.out")),
                r.tb.root().join(format!("race{i}.err")),
            );
            std::thread::spawn(move || {
                let status = Command::new(exe)
                    .arg("brief")
                    .env_clear()
                    .envs(env)
                    .current_dir(cwd)
                    .stdout(fs::File::create(&so).unwrap())
                    .stderr(fs::File::create(&se).unwrap())
                    .status()
                    .unwrap();
                Output {
                    status,
                    stdout: fs::read(&so).unwrap(),
                    stderr: fs::read(&se).unwrap(),
                }
            })
        })
        .collect();
    for h in handles {
        ok(&h.join().unwrap());
    }
    ok(&r.moa(&["status"]));
    assert_eq!(r.sockets().len(), 1, "{:?}", r.sockets());
    // A daemon that gets past the lock logs one start line; a second one would show here.
    let log = fs::read_to_string(r.tb.paths().log("default")).unwrap();
    let starts = log.matches("moa daemon starting for brain default").count();
    assert_eq!(starts, 1, "one daemon took the lock:\n{log}");
}

#[test]
fn without_moa_root_nothing_starts() {
    let r = rig(None);
    let line =
        "moa isn't switched over on this machine yet; moa switch does it, or try moa --sandbox\n";
    for exe in [r.moactl_path(), PathBuf::from(MOA)] {
        let args: &[&str] = if exe.ends_with("moactl") {
            &["brief"]
        } else {
            &["daemon"]
        };
        let o = Command::new(&exe)
            .args(args)
            .env_clear()
            .env("HOME", r.tb.root())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(&r.cwd)
            .output()
            .unwrap();
        // A daemon that refuses exits 1 too: a service started while the flag was gone is
        // started again (throttled), so it runs once `moa switch` puts the flag back.
        assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
        assert_eq!(format!("{}{}", out(&o), err(&o)), line);
    }
    assert!(!r.tb.root().join(".local").exists());
}

#[test]
fn errors_are_one_line_and_exit_1() {
    let r = typical();
    let o = r.moactl(&["task", "set", "999", "--status", "done"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), "no task #999\n");
    assert_eq!(out(&o), "");
}

/// L8's tripwire reaches the keep-awake switch: a daemon a test starts never looks for the
/// keep-awake program, even with one first on its `PATH` (a stand-in here, never the real
/// one), so `caffeinate on` is refused and writes nothing.
#[test]
fn a_test_daemon_never_keeps_the_machine_awake() {
    let r = typical();
    let bin = r.tb.root().join("keep-awake-bin");
    fs::create_dir_all(&bin).unwrap();
    for name in ["caffeinate", "systemd-inhibit"] {
        let program = bin.join(name);
        fs::write(&program, "#!/bin/sh\nexec sleep 30\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let path = path.to_str().unwrap();
    let o = r.run_as(&r.moactl_path(), &["caffeinate", "on"], &[("PATH", path)]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert_eq!(err(&o), "can't keep this machine awake here\n");
    assert!(!r.tb.paths().state_dir().join("caffeinate/on").exists());
}

#[test]
fn later_verbs_say_so_without_a_daemon() {
    let r = rig(None);
    let o = r.moactl(&["import-herdr"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), "moactl import-herdr isn't in this build yet\n");
    assert!(r.sockets().is_empty());
    assert!(!r.tb.paths().run_dir().exists());
}

/// `term` opens a shell in a folder that is there: a missing one is refused before any
/// daemon is asked (R16).
#[test]
fn term_needs_its_folder() {
    let r = typical();
    let o = r.moactl(&["term", "../nowhere"]);
    assert_eq!(o.status.code(), Some(1));
    // Named from the folder it was typed in, as the system spells it.
    let missing = fs::canonicalize(r.tb.root())
        .unwrap()
        .join("private/nowhere");
    assert_eq!(err(&o), format!("no folder {}\n", missing.display()));
    assert!(r.sockets().is_empty());
}

/// The folder is made first, as the spike did, and sent in its canonical form; with no
/// terminal linked the daemon then says so.
#[test]
fn open_makes_a_missing_folder() {
    let r = typical();
    let o = r.moactl(&["open", "../driftwood/new"]);
    let made = r.tb.root().join("private/driftwood/new");
    assert!(made.is_dir());
    // Named from the folder it was typed in, as the system spells it.
    let shown = fs::canonicalize(r.tb.root())
        .unwrap()
        .join("private/driftwood/new");
    assert_eq!(out(&o), format!("created {}\n", shown.display()));
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), "moa isn't open in a terminal yet; run moa first\n");
    // An existing folder is just used.
    let o = r.moactl(&["open", "."]);
    assert_eq!(out(&o), "");
    assert_eq!(err(&o), "moa isn't open in a terminal yet; run moa first\n");
}

#[test]
fn json_prints_data() {
    let r = typical();
    let o = r.moactl(&["task", "ls", "--json"]);
    ok(&o);
    assert_eq!(out(&o).lines().count(), 1, "one line");
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v.as_array().expect("an array").len(), 3, "{v}");
}

/// `moa upgrade` upgrades the daemon in place: the same process runs on, its program read
/// again (here the same build, which it says), and `moa build-id` names that build.
#[test]
fn moa_upgrade_keeps_the_pid() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    let before = r.moa(&["status"]);
    ok(&before);
    let build = build_of(&before);

    let o = r.moa(&["upgrade"]);
    ok(&o);
    assert_eq!(
        out(&o),
        format!("moa restarted on the same build ({build}); no newer build is installed\n")
    );
    let after = r.moa(&["status"]);
    ok(&after);
    assert_eq!(pid_of(&after), pid_of(&before));
    let id = r.moa(&["build-id"]);
    ok(&id);
    assert_eq!(out(&id), format!("{build}\n"));
    ok(&r.moactl(&["brief"]));
}

/// The build `moa status` names.
fn build_of(status: &Output) -> String {
    out(status)
        .split("build ")
        .nth(1)
        .expect("a build in the status")
        .split(',')
        .next()
        .unwrap()
        .to_string()
}

/// Another install: a copy of `moa` in `<root>/other`, with `moactl` beside it.
fn other_install(r: &Rig) -> PathBuf {
    let dir = r.tb.root().join("other");
    fs::create_dir_all(&dir).unwrap();
    // Another path is another build id.
    fs::copy(MOA, dir.join("moa")).unwrap();
    moa_testkit::first_run(&dir.join("moa"), &["build-id"]);
    symlink(dir.join("moa"), dir.join("moactl")).unwrap();
    dir
}

/// L1's refusal, as another install's `moactl` prints it: the daemon runs `moa` (the rig's
/// `moactl` has no `moa` beside it, so its real path), and this one is `<other>/moa`.
fn refused_line(other: &Path) -> String {
    format!(
        "moa: brain 'default' is run by {}; this moa is {}. Use that one, or stop the daemon \
         first: moa shutdown\n",
        fs::canonicalize(MOA).unwrap().display(),
        other.join("moa").display()
    )
}

/// L1: a client from another install never stops the daemon; it is refused.
#[test]
fn another_install_is_refused_not_restarted() {
    let r = typical();
    let other = other_install(&r);
    ok(&r.moactl(&["brief"]));
    let before = r.moa(&["status"]);
    ok(&before);

    let o = r.run_as(&other.join("moactl"), &["brief"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), refused_line(&other));
    assert_eq!(out(&o), "");
    let after = r.run_as(&other.join("moa"), &["status"], &[]);
    ok(&after);
    assert_eq!(pid_of(&after), pid_of(&before));
    assert_eq!(build_of(&after), build_of(&before));
}

/// Review Focus 3: calls alternating between two installs on one root never restart the
/// daemon: one pid throughout, and every call from the other install is refused.
#[test]
fn two_installs_never_restart_each_other() {
    let r = typical();
    let other = other_install(&r);
    ok(&r.moactl(&["brief"]));
    let pid = pid_of(&r.moa(&["status"]));
    for i in 0..10 {
        if i % 2 == 0 {
            ok(&r.moactl(&["task", "ls"]));
        } else {
            let o = r.run_as(&other.join("moactl"), &["task", "ls"], &[]);
            assert_eq!(o.status.code(), Some(1), "call {i}");
            assert_eq!(err(&o), refused_line(&other), "call {i}");
        }
        let status = r.moa(&["status"]);
        ok(&status);
        assert_eq!(pid_of(&status), pid, "call {i}");
    }
}

/// The program a started daemon runs and upgrades into (`MOA_EXE`, as its hello names it).
fn daemon_exe(r: &Rig) -> Option<String> {
    let opts = moa_client::ClientOptions {
        paths: r.tb.paths(),
        brain: moa_core::config::BrainName::default_brain(),
        client: "ctl-test",
        caller: moa_core::state::CallerInfo::default(),
        autostart: None,
        on_mismatch: moa_client::OnMismatch::Accept,
        build: String::new(),
        upgrade_wait: moa_client::UPGRADE_WAIT,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = moa_client::Client::connect(opts).await.expect("running");
        client.hello().exe.clone()
    })
}

/// L2: autostart hands the daemon the path that was run, links kept, so it follows a
/// profile link across upgrades. Run as `moactl`, the `moa` beside it is that path.
#[test]
fn autostart_passes_the_path_you_ran() {
    let r = typical();
    let moa = r.tb.root().join("bin/moa");
    symlink(MOA, &moa).unwrap();
    let ran = moa.display().to_string();

    ok(&r.run_as(&moa, &["task", "ls"], &[]));
    assert_eq!(daemon_exe(&r).as_deref(), Some(ran.as_str()));
    ok(&r.moa(&["shutdown"]));

    ok(&r.moactl(&["brief"]));
    assert_eq!(daemon_exe(&r).as_deref(), Some(ran.as_str()));
}

#[test]
fn the_caller_reaches_the_daemon() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    // S1's moa id is a uuid whose handle is `3f9a1c52`.
    let ls = r.moactl(&["ls", "--all", "--json"]);
    ok(&ls);
    let rows: serde_json::Value = serde_json::from_str(&out(&ls)).unwrap();
    let id = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["title"] == "Wire up the dimmer")
        .expect("S1 is there")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let o = r.run_as(Path::new(MOA), &["status"], &[("MOA_SESSION", &id)]);
    ok(&o);
    assert!(out(&o).contains("you are: 3f9a1c52\n"), "{}", out(&o));
    let o = r.moa(&["status"]);
    ok(&o);
    assert!(
        out(&o).contains("you are: unknown in lantern\n"),
        "{}",
        out(&o)
    );
}

#[test]
fn status_prints_four_lines_in_state_order() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    let o = r.moa(&["status"]);
    ok(&o);
    let text = out(&o);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert_eq!(lines[3], "terminal: not connected");
    assert!(
        lines[0].starts_with("moa default: running, build ") && lines[0].ends_with(" launches"),
        "{}",
        lines[0]
    );
    let sessions = lines[2]
        .strip_prefix("sessions: ")
        .expect("a sessions line");
    let words: Vec<&str> = sessions
        .split(", ")
        .map(|p| p.split(' ').next().unwrap())
        .collect();
    let order: Vec<String> = moa_core::live::DisplayState::ALL
        .iter()
        .map(|d| moa_core::publish::word(*d))
        .collect();
    let mut at = 0;
    for w in &words {
        let i = order
            .iter()
            .position(|o| o == w)
            .unwrap_or_else(|| panic!("{w}"));
        assert!(i >= at, "{sessions}");
        at = i;
    }
    assert!(!sessions.contains(" 0"), "zeros are left out: {sessions}");
}

#[test]
fn status_without_a_daemon_says_so_and_starts_nothing() {
    let r = typical();
    let o = r.moa(&["status"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), "the default brain's moa isn't running\n");
    assert!(r.sockets().is_empty());
}

#[test]
fn a_brain_missing_from_the_config_is_named() {
    let r = rig(Some("[brains.work]\nfolders = []\n"));
    let o = r.run_as(Path::new(MOA), &["status", "--brain", "ghost"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        format!(
            "there's no brain named ghost in {}\n",
            r.tb.paths().config_file().display()
        )
    );
    let o = r.run_as(&r.moactl_path(), &["brief"], &[("MOA_BRAIN", "ghost")]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).starts_with("there's no brain named ghost in "),
        "{}",
        err(&o)
    );
    assert!(r.sockets().is_empty());
}

#[test]
fn bad_brain_names_say_where_they_came_from() {
    let r = rig(None);
    let o = r.run_as(&r.moactl_path(), &["brief"], &[("MOA_BRAIN", "Bad Name")]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).starts_with("MOA_BRAIN: \"Bad Name\" isn't a brain name (use "),
        "{}",
        err(&o)
    );
    let o = r.moa(&["status", "--brain", "Bad"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).starts_with("--brain: \"Bad\" isn't a brain name (use "),
        "{}",
        err(&o)
    );
}

#[test]
fn moa_daemon_reports_already_running_and_exits_0() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    let o = r.moa(&["daemon"]);
    ok(&o);
    assert_eq!(
        format!("{}{}", out(&o), err(&o)),
        "the default brain's moa is already running\n"
    );
}

#[test]
fn offline_tools_refuse_a_running_brain() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    let db = r.tb.db("default");
    let line =
        "the default brain's moa is running; stop it first with: moa shutdown --brain default\n";
    let into = r.tb.root().join("x.db");
    let o = r.moa(&[
        "export-spike",
        "--from",
        db.to_str().unwrap(),
        "--into",
        into.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), line);
    assert!(!into.exists());
    // `adopt-spike --into` the running brain's file is refused for the same reason.
    let spike = r.tb.root().join("spike.db");
    fs::write(&spike, b"").unwrap();
    let o = r.moa(&[
        "adopt-spike",
        "--from",
        spike.to_str().unwrap(),
        "--into",
        db.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), line);
}

#[test]
fn adopt_spike_makes_the_brain_folder() {
    let r = rig(None);
    let home = r.tb.root().join("spike-home");
    fs::create_dir_all(&home).unwrap();
    let spike = r.tb.root().join("spike.db");
    moa_testkit::SpikeFixture::write(&spike, moa_testkit::Scenario::Typical, &home).unwrap();
    let into = r.tb.db("default");
    assert!(!into.parent().unwrap().exists());
    let o = r.moa(&[
        "adopt-spike",
        "--from",
        spike.to_str().unwrap(),
        "--into",
        into.to_str().unwrap(),
        "--tz",
        "UTC",
    ]);
    ok(&o);
    assert!(into.is_file());
    let mode = fs::metadata(into.parent().unwrap())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);

    // Any other missing folder is still refused.
    let elsewhere = r.tb.root().join("nowhere/moa.db");
    let o = r.moa(&[
        "adopt-spike",
        "--from",
        spike.to_str().unwrap(),
        "--into",
        elsewhere.to_str().unwrap(),
        "--tz",
        "UTC",
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("doesn't exist"), "{}", err(&o));
}

#[test]
fn shutdown_stops_it() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    assert_eq!(r.sockets().len(), 1);
    let o = r.moa(&["shutdown"]);
    ok(&o);
    assert!(
        r.sockets().is_empty(),
        "the socket is gone right after exit"
    );
    let o = r.moa(&["shutdown"]);
    ok(&o);
    assert!(out(&o).contains("isn't running"), "{}", out(&o));
}

#[test]
fn an_unlisted_account_may_not_write() {
    let r = rig(Some(
        "[accounts.acct-a]\nkind = \"claude\"\nstore = \"~/.claude-acct-a\"\n",
    ));
    let o = r.run_as(
        &r.moactl_path(),
        &["note", "x"],
        &[(
            "CLAUDE_CONFIG_DIR",
            r.tb.root().join(".claude-other").to_str().unwrap(),
        )],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "~/.claude-other isn't an account in moa.toml, so moa won't save anything from it; \
         add it under [accounts] or set MOA_BRAIN\n"
    );
    assert_eq!(out(&o), "");
    assert!(r.sockets().is_empty());
    assert!(!r.tb.paths().run_dir().exists(), "nothing was started");
    // With no CLAUDE_CONFIG_DIR the store is ~/.claude.
    let o = r.moactl(&["note", "x"]);
    assert!(
        err(&o).starts_with("~/.claude isn't an account in moa.toml"),
        "{}",
        err(&o)
    );
    // In a tab moa opened (a terminal, a split), `MOA_BRAIN` says whose it is: the write
    // goes to that brain, whatever the store.
    let o = r.run_as(
        &r.moactl_path(),
        &["note", "x"],
        &[("MOA_BRAIN", "default")],
    );
    ok(&o);
}

/// M1: the daemon launches nothing for data verbs. (`launches` counts processes the daemon
/// launched, not daemon starts.)
#[test]
fn cli_flow_launches_nothing_after_start() {
    let r = typical();
    ok(&r.moactl(&["brief"]));
    let verbs: [&[&str]; 10] = [
        &["attention"],
        &["ls"],
        &["ls", "--all"],
        &["find", "lantern"],
        &["project", "Lantern"],
        &["task", "ls"],
        &["task", "add", "Lantern", "Solder", "--due", "fri"],
        &["note", "volts", "--project", "Lantern"],
        &["group", "add", "Work/Infra"],
        &["suggestion", "ls"],
    ];
    for v in verbs {
        let o = r.moactl(v);
        assert!(o.status.success(), "{v:?}: {}{}", out(&o), err(&o));
    }
    let o = r.moa(&["status"]);
    ok(&o);
    assert!(out(&o).contains(" 0 launches"), "{}", out(&o));
}

/// M7: `moactl open <path>` goes to the brain the folder it opens belongs to, not the one of
/// the folder it was typed in. `acct-b` writes to `work` except in `~/private`: typed in
/// `~/private/lantern`, opening `~/work/beacon` goes to `work`. With `MOA_BRAIN` set, that
/// says where it goes, as before.
#[test]
fn open_goes_to_the_brain_of_the_folder_it_opens() {
    let r = rig(Some(
        r#"
[brains.default]
folders = ["~/private"]

[brains.work]
folders = ["~/work"]

[accounts.acct-b]
kind = "claude"
store = "~/.claude-b"
brain = "work"
except = ["~/private"]
"#,
    ));
    let store = r.tb.root().join(".claude-b");
    fs::create_dir_all(&store).unwrap();
    let store = store.to_str().unwrap();
    let target = r.tb.root().join("work/beacon");
    fs::create_dir_all(&target).unwrap();
    let target = target.to_str().unwrap();
    let o = r.run_as(
        &r.moactl_path(),
        &["open", target],
        &[("CLAUDE_CONFIG_DIR", store)],
    );
    assert_eq!(err(&o), "moa isn't open in a terminal yet; run moa first\n");
    assert_eq!(r.sockets(), ["work.sock"]);

    let o = r.run_as(
        &r.moactl_path(),
        &["open", target],
        &[("CLAUDE_CONFIG_DIR", store), ("MOA_BRAIN", "default")],
    );
    assert_eq!(err(&o), "moa isn't open in a terminal yet; run moa first\n");
    let mut sockets = r.sockets();
    sockets.sort();
    assert_eq!(sockets, ["default.sock", "work.sock"]);
}

/// The `task add PROJECT TITLE` reply's id: `task #N added`.
fn added_id(o: &Output) -> String {
    ok(o);
    let text = out(o);
    text.trim_end()
        .strip_prefix("task #")
        .and_then(|t| t.strip_suffix(" added"))
        .unwrap_or_else(|| panic!("not an add reply: {text}"))
        .to_string()
}

/// The coach's verbs, end to end through a real daemon: steps under a parent, `--blocks` and
/// `--look`, a skip, both steps done (the parent turns done), `task show` with all of it,
/// then `project set --hint` and `project rename`. (`send` needs a live agent; its core
/// tests cover it.)
#[test]
fn coach_verbs_end_to_end() {
    use jiff::{ToSpan, Zoned, tz::TimeZone};
    let r = typical();
    let today = || {
        let tz = TimeZone::posix(moa_testkit::brain::TYPICAL_TZ).unwrap();
        Zoned::now().with_time_zone(tz).date()
    };

    // 1. A parent and two steps under it, and a task for it to block.
    let parent = added_id(&r.moactl(&["task", "add", "Lantern", "Ship", "the", "beta"]));
    let s1 = added_id(&r.moactl(&["task", "add", "Lantern", "Write notes", "--under", &parent]));
    let s2 = added_id(&r.moactl(&[
        "task",
        "add",
        "Lantern",
        "Tag the build",
        "--under",
        &parent,
    ]));
    let launch = added_id(&r.moactl(&["task", "add", "Lantern", "Announce it"]));

    // 2. What it blocks, then when to look again.
    ok(&r.moactl(&["task", "set", &parent, "--blocks", &launch]));
    let before = today();
    ok(&r.moactl(&["task", "set", &parent, "--look", "in 3 days"]));
    let after = today();

    // 3. Skipped once, while it is open.
    ok(&r.moactl(&["task", "skip", &parent]));

    // 4. Both steps done: the parent is done with them.
    ok(&r.moactl(&["task", "set", &s1, "--status", "done"]));
    ok(&r.moactl(&["task", "set", &s2, "--status", "done"]));

    // 5. `task show` has it all.
    let o = r.moactl(&["task", "show", &parent]);
    ok(&o);
    let text = out(&o);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with(&format!("#{parent} Ship the beta · done · Lantern")),
        "{text}"
    );
    assert_eq!(
        lines[1],
        format!("  blocks: #{launch} Announce it"),
        "{text}"
    );
    let look = lines[2].strip_prefix("  look again: ").expect(&text);
    assert!(
        [before + 3.days(), after + 3.days()]
            .iter()
            .any(|d| d.to_string() == look),
        "{text}"
    );
    assert_eq!(
        lines[3..6],
        [
            "  steps:".to_string(),
            format!("    #{s1} Write notes · done"),
            format!("    #{s2} Tag the build · done"),
        ],
        "{text}"
    );
    assert_eq!(lines[6], "  history (newest first):", "{text}");
    // Newest first: the skip, then each step's breakdown, the later one first.
    let kinds: Vec<&str> = lines[7..]
        .iter()
        .map(|l| l.trim_start().splitn(3, ' ').nth(2).expect(&text))
        .collect();
    assert_eq!(
        kinds,
        [
            "skipped".to_string(),
            format!("broke_down step {s2}"),
            format!("broke_down step {s1}"),
        ],
        "{text}"
    );

    // A done task can't be skipped.
    let o = r.moactl(&["task", "skip", &parent]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        format!("task #{parent} is done; only an open task can be skipped\n")
    );

    // 6. The project's hint, then a new name; its tasks go with it.
    ok(&r.moactl(&["project", "set", "Lantern", "--hint", "beta out"]));
    let o = r.moactl(&["project", "rename", "Lantern", "Beacon"]);
    ok(&o);
    assert_eq!(out(&o), "renamed project Lantern → Beacon\n");
    let o = r.moactl(&["project", "Beacon", "--json"]);
    ok(&o);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["project"]["name"], "Beacon", "{v}");
    assert_eq!(v["project"]["hint"], "beta out", "{v}");
    let o = r.moactl(&["task", "show", &parent]);
    ok(&o);
    assert!(
        out(&o).starts_with(&format!("#{parent} Ship the beta · done · Beacon")),
        "{}",
        out(&o)
    );
}

/// The number in `… #N…` after `prefix`.
fn id_after(text: &str, prefix: &str) -> String {
    let after = text
        .split(prefix)
        .nth(1)
        .unwrap_or_else(|| panic!("no {prefix:?} in {text}"));
    after.chars().take_while(char::is_ascii_digit).collect()
}

/// A card with choices made by `moactl suggest`, answered by its number with `moactl
/// suggestion answer`: the task's history says it was carded and what was chosen, and the
/// choice's action ran.
#[test]
fn a_choice_card_from_moactl_to_history() {
    let r = typical();
    let o = r.moactl(&["task", "add", "Lantern", "Solder", "the", "board"]);
    ok(&o);
    let task = id_after(&out(&o), "task #");
    let o = r.moactl(&[
        "suggest",
        "Solder the board today?",
        "--task",
        &task,
        "--choice",
        "do that",
        "--do",
        &format!("task set {task} --priority p1"),
        "--choice",
        "help me buy it",
    ]);
    ok(&o);
    let card = id_after(&out(&o), "suggestion #");
    ok(&r.moactl(&["suggestion", "answer", &card, "1"]));
    let o = r.moactl(&["task", "show", &task]);
    ok(&o);
    let shown = out(&o);
    assert!(shown.contains(&format!("carded #{card}")), "{shown}");
    assert!(shown.contains("chose do that"), "{shown}");
    let o = r.moactl(&["--json", "task", "show", &task]);
    ok(&o);
    assert!(out(&o).contains(r#""priority":"p1""#), "{}", out(&o));
}
