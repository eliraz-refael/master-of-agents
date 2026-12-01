//! `moa switch back` (L7, call 21): from every state a switch can leave, the spike runs as
//! before, no agent is killed and no record is lost.
//!
//! The switched states are made by Task 11's real `moa switch` on its spike-like rig
//! (`switch_rig`): a TempBrain root, the spike copied into it, sandbox servers by the spike's
//! own names. The spike's own `layout apply` runs from that copy, its console on a fake ACP
//! adapter. Nothing runs outside the test's /tmp root.

mod switch_rig;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use moa_testkit::{ids, wait_for};
use rusqlite::Connection;
use serde_json::json;
use switch_rig::*;

/// A switch run to its end.
fn switched(r: &Rig) {
    let o = r.switch(&[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
}

/// The stamp of the last switch.
fn stamp(r: &Rig) -> String {
    r.progress()["stamp"].as_str().unwrap().to_string()
}

fn stamp_dir(r: &Rig) -> PathBuf {
    r.tb.paths().data_dir().join("switch").join(stamp(r))
}

/// The agents of brain `b`'s server: untagged panes, and the one in the spot (`agent`).
fn agents(r: &Rig, b: &str) -> Vec<Pane> {
    r.panes(b)
        .into_iter()
        .filter(|p| p.panel.is_empty() || p.panel == "agent")
        .collect()
}

/// Every `@moa_view` on brain `b`'s server, unset ones left out.
fn views(r: &Rig, b: &str) -> Vec<String> {
    r.spike_tmux(b, &["list-panes", "-a", "-F", "#{@moa_view}"])
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// The service files a sandbox switch wrote (it registers none).
fn service_files(r: &Rig) -> Vec<PathBuf> {
    let paths = r.tb.paths();
    [paths.launch_agents_dir(), paths.systemd_user_dir()]
        .iter()
        .flat_map(|d| fs::read_dir(d).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().contains("moa"))
        .collect()
}

/// `sqlite3 .dump` of a database and the files beside it, read from a copy so nothing is left
/// beside the original.
fn dump(db: &Path) -> String {
    let dir = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
    let copy = dir.path().join("copy.db");
    fs::copy(db, &copy).unwrap();
    for end in ["-wal", "-shm"] {
        if with_end(db, end).exists() {
            fs::copy(with_end(db, end), with_end(&copy, end)).unwrap();
        }
    }
    let o = Command::new("sqlite3")
        .arg(&copy)
        .arg(".dump")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    out(&o)
}

/// A hash and inode of each of the spike's own DB files: what a switch back that never
/// touches them leaves.
fn spike_files(r: &Rig) -> BTreeMap<PathBuf, (u64, Vec<u8>)> {
    let mut out = BTreeMap::new();
    for db in r.dbs() {
        for end in ["", "-wal", "-shm", "-journal"] {
            let p = with_end(&db, end);
            if let Ok(meta) = fs::metadata(&p) {
                out.insert(p.clone(), (meta.ino(), fs::read(&p).unwrap()));
            }
        }
    }
    out
}

/// Files named `<spike db>.frozen-*` beside either spike DB.
fn frozen_files(r: &Rig) -> Vec<PathBuf> {
    r.dbs()
        .iter()
        .flat_map(|db| {
            let name = db.file_name().unwrap().to_string_lossy().into_owned();
            fs::read_dir(db.parent().unwrap())
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(move |p| {
                    p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(&format!("{name}.frozen-"))
                })
        })
        .collect()
}

/// A switch paused at its first import (the default brain's), with the flag set and the
/// spike's consoles stopped.
fn paused_switch(r: &Rig) -> (Owned, PathBuf) {
    let pause = pause::fresh(r.root());
    let mut cmd = r.command(&[]);
    cmd.env("MOA_TEST_OFFLINE_PAUSE", &pause);
    let mut switch = Owned::spawn(&mut cmd);
    let paused = wait_for(LIMIT, || {
        if r.flag().exists() {
            Some(true)
        } else {
            switch.try_wait().unwrap().map(|_| false)
        }
    });
    assert_eq!(paused, Some(true), "the switch never set the flag");
    // At step 5, past the consoles' stop: the import waits for the test.
    let importing = wait_for(LIMIT, || (r.progress()["step"] == 5).then_some(()));
    assert!(importing.is_some(), "{}", r.progress());
    (switch, pause)
}

/// What a Ctrl-C does to a switch: it ends where it is, and no undo runs.
fn cut_short(mut switch: Owned) {
    switch.kill().unwrap();
    switch.wait().unwrap();
}

/// The closing line of every switch back that went through.
const BACK: &str = "the spike is back: run moa (and moa work) in a new terminal tab";

/// The full way back, from a switch that went through: the spike's DBs are exports of v1's,
/// the frozen ones kept beside them and backed up; the flag, the daemons and their services
/// gone; every agent where it was, the same process; no panel of moa's left; and the spike's
/// cockpit built again by its own `layout apply`.
#[test]
fn switch_back_restores_the_spike_files() {
    let r = rig();
    r.spike_servers();
    let before: BTreeMap<&str, Vec<Pane>> = ["default", "work"].map(|b| (b, agents(&r, b))).into();
    // The spike launcher's environment, which the switch takes off its servers.
    r.as_launched();
    let env_before: BTreeMap<&str, Vec<String>> =
        ["default", "work"].map(|b| (b, r.spike_env(b))).into();
    switched(&r);
    assert!(
        !service_files(&r).is_empty(),
        "the switch wrote no service file"
    );
    let stamp = stamp(&r);
    let dir = stamp_dir(&r);
    let sessions = |db: &Path| -> i64 {
        let c =
            Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        c.query_row("SELECT count(*) FROM sessions", [], |row| row.get(0))
            .unwrap()
    };
    let had: Vec<i64> = r.dbs().iter().map(|db| sessions(db)).collect();

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert!(stdout.contains(BACK), "{stdout}");

    // The spike's files.
    for ((db, b), n) in r.dbs().iter().zip(["default", "work"]).zip(&had) {
        let frozen = with_end(db, &format!(".frozen-{stamp}"));
        assert!(frozen.exists(), "{b}: no {}", frozen.display());
        assert!(dir.join(format!("{b}.frozen.db")).exists(), "{b}");
        // An export of v1's brain, in the spike's own format, with every session.
        assert_eq!(sessions(db), *n, "{b}");
        assert_ne!(
            fs::metadata(db).unwrap().ino(),
            fs::metadata(&frozen).unwrap().ino()
        );
    }
    // The flag, the daemons and their services.
    assert!(!r.flag().exists());
    for b in ["default", "work"] {
        assert!(
            !r.tb.paths().socket(b).unwrap().exists(),
            "{b}: moa still runs"
        );
    }
    assert!(service_files(&r).is_empty(), "{:?}", service_files(&r));
    // The cockpit: every agent kept its pane and its process; no panel of moa's is left.
    for (b, was) in &before {
        let now = r.panes(b);
        for a in was {
            assert!(
                now.iter().any(|p| p.id == a.id && p.pid == a.pid),
                "{b}: {a:?} gone from {now:?}"
            );
        }
        assert!(views(&r, b).is_empty(), "{b}: {:?}", views(&r, b));
        // No panel of moa's runs anywhere, nor its hidden session's shell.
        let moa = r.root().join("bin/moa");
        let panel = format!("{} panel ", moa.display());
        for p in r.panes(b) {
            assert!(!p.start.contains(&panel), "{b}: {p:?}");
            assert_ne!(p.start.trim(), "/bin/sh -s", "{b}: {p:?}");
        }
        let sessions = r.spike_tmux(b, &["list-sessions", "-F", "#{session_name}"]);
        assert!(!sessions.lines().any(|s| s == "_moa"), "{b}: {sessions}");
        // The spike's own commands built its cockpit again.
        assert!(
            r.panes(b).iter().any(|p| p.panel == "console"),
            "{b}: no console in {:?}",
            r.panes(b)
        );
        // With the environment its launcher gave the server: the spike's panels and the tabs
        // it opens read their brain, DB, server and account from it.
        assert_eq!(r.spike_env(b), env_before[b], "{b}");
    }
    let progress = r.progress();
    assert_eq!(progress["state"], "undone", "{progress}");
    // Only names, steps and counts: no record of the spike's.
    let log = fs::read_to_string(r.tb.paths().log_dir().join("switch.log")).unwrap();
    assert!(log.contains(BACK), "{log}");
    for token in moa_testkit::SpikeFixture::brain(moa_testkit::Scenario::Typical).tokens() {
        assert!(!stdout.contains(&token), "{token:?} in:\n{stdout}");
    }
}

/// Without step 6's record of the spike launcher's environment (a switch from before it was
/// kept, or one taken off the server by hand), switch back gives each server what the
/// launcher would: `brain.sh`'s variables, and what the brain's `.env` sets, from the copy
/// the switch kept (a later edit of the file doesn't count).
#[test]
fn switch_back_without_the_record_sets_the_launchers_environment() {
    let r = rig();
    r.spike_servers();
    r.as_launched();
    let env_before: BTreeMap<&str, Vec<String>> =
        ["default", "work"].map(|b| (b, r.spike_env(b))).into();
    switched(&r);
    for b in ["default", "work"] {
        let kept = stamp_dir(&r).join(format!("{b}.spike-env"));
        assert!(kept.is_file(), "{b}: step 6 kept no record");
        fs::remove_file(kept).unwrap();
    }
    r.env_file("default", "MOA_ACCOUNT=acct-z\n");
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    // The spike's folder as switch back found it: `/tmp` may read `/private/tmp` on macOS.
    let spelled = |lines: Vec<String>| -> Vec<String> {
        lines
            .into_iter()
            .map(|l| l.replace("=/private/tmp/", "=/tmp/"))
            .collect()
    };
    for b in ["default", "work"] {
        assert_eq!(
            spelled(r.spike_env(b)),
            spelled(env_before[b].clone()),
            "{b}"
        );
    }
    assert!(env_before["default"].contains(&"MOA_OPEN_ACCOUNT=acct-b".to_string()));
}

/// A record of the spike's environment that is there but can't be read stops switch back,
/// saying so, rather than be replaced by a guess.
#[test]
fn switch_back_stops_on_an_unreadable_record() {
    let r = rig();
    r.spike_servers();
    r.as_launched();
    switched(&r);
    let kept = stamp_dir(&r).join("work.spike-env");
    fs::remove_file(&kept).unwrap();
    fs::create_dir(&kept).unwrap();
    let o = r.back();
    let said = format!("{}{}", out(&o), err(&o));
    assert!(!o.status.success(), "{said}");
    assert!(
        said.contains("the switch's record of the work brain's terminal environment"),
        "{said}"
    );
    assert_eq!(r.spike_env("work"), Vec::<String>::new());
}

/// Review Focus 3: a second switch back says so and changes nothing.
#[test]
fn switch_back_twice_is_fine() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    // What moa keeps, leaving out what the spike's own running panels write.
    let kept = || {
        r.tree()
            .into_iter()
            .filter(|(p, _)| {
                let s = p.to_string_lossy();
                !(s.contains("brain.db") && !s.contains("frozen")) && !s.ends_with(".err")
            })
            .collect::<BTreeMap<_, _>>()
    };
    let before = kept();
    let panes: BTreeMap<&str, Vec<Pane>> = ["default", "work"].map(|b| (b, r.panes(b))).into();

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("the spike is already back"), "{}", out(&o));
    assert!(!out(&o).contains("step "), "{}", out(&o));
    assert_eq!(kept(), before);
    for (b, was) in &panes {
        let now = r.panes(b);
        for p in was {
            assert!(
                now.iter().any(|n| n.id == p.id && n.pid == p.pid),
                "{b}: {p:?}"
            );
        }
    }
}

/// A stray `brain.db-shm` at a spike path, there once the frozen DB has moved (a spike program
/// that still had it open): the export refuses and writes nothing, the flag stays, and a run
/// after the file is gone completes.
#[test]
fn switch_back_stops_on_a_leftover_file() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let pause = pause::fresh(r.root());
    let mut cmd = r.back_command();
    cmd.env("MOA_TEST_OFFLINE_PAUSE", &pause);
    let mut back = Owned::spawn(&mut cmd);
    // Both spike DBs frozen: the next thing is the default brain's export, which waits.
    let frozen = wait_for(LOADED, || {
        if frozen_files(&r).len() >= 2 {
            Some(true)
        } else {
            back.try_wait().unwrap().map(|_| false)
        }
    });
    assert_eq!(frozen, Some(true), "the spike's DBs were never frozen");
    let stray = with_end(&r.dbs()[0], "-shm");
    fs::write(&stray, b"").unwrap();
    assert!(release(&pause, &mut back), "the export never paused");
    let o = ended(back);
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(
        stdout.contains("brain.db-shm is in the way; nothing was written"),
        "{stdout}"
    );
    assert!(!r.dbs()[0].exists(), "something was written: {stdout}");
    assert!(r.flag().exists(), "the flag went: {stdout}");
    assert_eq!(fs::read(&stray).unwrap(), b"");

    fs::remove_file(&stray).unwrap();
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains(BACK), "{}", out(&o));
    assert!(r.dbs()[0].exists());
    assert!(!r.flag().exists());
}

/// Before a frozen DB moves, its own `VACUUM INTO` copy is made: the same records.
#[test]
fn the_frozen_db_is_backed_up_before_it_moves() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let stamp = stamp(&r);
    for (db, b) in r.dbs().iter().zip(["default", "work"]) {
        let frozen = with_end(db, &format!(".frozen-{stamp}"));
        let backup = stamp_dir(&r).join(format!("{b}.frozen.db"));
        let (a, f) = (dump(&backup), dump(&frozen));
        assert!(f.contains("CREATE TABLE"), "{b}: {f}");
        assert_eq!(a, f, "{b}");
        // A backup alone, with nothing beside it.
        assert!(!with_end(&backup, "-wal").exists(), "{b}");
    }
}

/// A home that was never switched: no flag, and no progress or only one that changed
/// nothing. Switch back says so and touches nothing; above all it never freezes a spike DB
/// that has no v1 brain behind it.
#[test]
fn a_home_never_switched_is_already_back() {
    let r = rig_with_asks();
    r.spike_servers();
    let check = |r: &Rig| {
        let before = r.tree();
        let spike = spike_files(r);
        let consoles = [r.console("default"), r.console("work")];
        let o = r.back();
        assert!(o.status.success(), "{}{}", out(&o), err(&o));
        assert!(out(&o).contains("the spike is already back"), "{}", out(&o));
        assert_eq!(r.tree(), before);
        assert_eq!(spike_files(r), spike);
        assert!(frozen_files(r).is_empty());
        assert_eq!([r.console("default"), r.console("work")], consoles);
    };
    // Never switched at all.
    check(&r);
    // A switch refused at step 2 (asks waiting): it changed nothing.
    let o = r.switch(&[]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    check(&r);
    // A switch cut short in step 2, as its progress says, with no flag.
    let switch = r.tb.paths().data_dir().join("switch");
    let dir = switch.join("20261129T000000Z");
    fs::create_dir_all(&dir).unwrap();
    let p = json!({
        "stamp": "20261129T000000Z", "state": "running", "step": 2, "imported": [],
        "set_aside": [], "toml_bak": null, "scope_bak": null, "consoles": [],
    });
    fs::write(dir.join("progress"), p.to_string()).unwrap();
    fs::write(switch.join("current"), "20261129T000000Z\n").unwrap();
    check(&r);
}

/// (a) A switch cut short with the flag up and no brain imported: the consoles run their own
/// command again, the old moa.toml is back, the flag is gone, no spike DB is touched, and the
/// hooks that came meanwhile are kept with the backups, never played into the spike.
#[test]
fn switch_back_from_the_flag_before_any_import() {
    let r = rig();
    r.spike_servers();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];
    let old = "# an earlier moa.toml\n";
    fs::write(r.moa_toml(), old).unwrap();
    let spike = spike_files(&r);
    let (switch, _pause) = paused_switch(&r);
    forwarded_stop(&r, &r.dbs()[1], ids::S1_WORKING);
    let spool = r.tb.paths().spool("work");
    let held = fs::read(&spool).expect("the work brain's spool");
    cut_short(switch);
    assert_ne!(
        r.console("default").start,
        consoles[0].1.start,
        "not stopped"
    );

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert!(stdout.contains(BACK), "{stdout}");
    assert!(
        stdout.contains("the spike's own brains were never changed"),
        "{stdout}"
    );
    for (b, before) in &consoles {
        let now = r.console(b);
        assert_eq!(now.id, before.id, "{b}");
        assert_eq!(now.start, before.start, "{b}");
        let option = r.spike_tmux(
            b,
            &["show-options", "-pqv", "-t", &now.id, "@moa_switch_start"],
        );
        assert_eq!(option, "", "{b}");
    }
    assert!(!r.flag().exists());
    assert_eq!(fs::read_to_string(r.moa_toml()).unwrap(), old);
    let baks: Vec<_> = fs::read_dir(r.tb.paths().config_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-"))
        .collect();
    assert!(baks.is_empty(), "{baks:?}");
    assert_eq!(spike_files(&r), spike);
    assert!(frozen_files(&r).is_empty());
    assert!(r.v1_dbs().is_empty(), "{:?}", r.v1_dbs());
    // The hook is kept, not played into the spike, and counted.
    assert!(
        stdout.contains("1 hook came while moa was stopped; they're kept in"),
        "{stdout}"
    );
    assert!(!spool.exists());
    let kept: Vec<Vec<u8>> = fs::read_dir(stamp_dir(&r))
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("work.spool"))
        .map(|e| fs::read(e.path()).unwrap())
        .collect();
    assert_eq!(kept, [held]);
    assert_eq!(r.progress()["state"], "undone");
    // And the spike is the user's again: a second switch back has nothing to do.
    let o = r.back();
    assert!(out(&o).contains("the spike is already back"), "{}", out(&o));
}

/// (b) A switch cut short in the work brain's import, after the default brain's went in and
/// an old v1 brain of work's was set aside. No v1 moa ran, so nothing is exported over the
/// spike: the imported brain and the half-made one go to the switch's folder, the old one
/// comes back, and the spike's DBs are as they were.
#[test]
fn switch_back_from_the_middle_of_the_import() {
    let r = rig();
    r.spike_servers();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    let spike = spike_files(&r);
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    // The work brain's old DB is set aside: the switch is at its import.
    let aside = wait_for(LOADED, || set_aside_done(&r, "work", &[""]).then_some(()));
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    // What the import had made of the work brain when it was cut short.
    fs::write(&work_db, b"half an import").unwrap();
    let default_db = fs::read(r.tb.paths().db("default")).unwrap();

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert!(
        stdout.contains("the spike's own brains were never changed"),
        "{stdout}"
    );
    assert_eq!(spike_files(&r), spike);
    assert!(frozen_files(&r).is_empty());
    let dir = stamp_dir(&r);
    assert_eq!(
        fs::read(dir.join("default.imported.db")).unwrap(),
        default_db
    );
    assert_eq!(
        fs::read(dir.join("work.unfinished.db")).unwrap(),
        b"half an import"
    );
    assert!(!r.tb.paths().db("default").exists());
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    for (b, before) in &consoles {
        let now = r.console(b);
        assert_eq!(
            (now.id.as_str(), now.start.as_str()),
            (before.id.as_str(), before.start.as_str())
        );
    }
    assert!(!r.flag().exists());
    assert!(!r.moa_toml().exists());
}

/// A switch stopped at step 6 has had moa's daemons and needs its brains exported, but step
/// 7 never ended the spike's panels. One of them holding the spike DB open would go on using
/// the frozen file, and its close would take the new DB's `-wal` with it. Switch back ends
/// the panels step 1 saw, and waits for them, before it freezes anything.
#[test]
fn a_live_spike_panel_is_ended_before_the_freeze() {
    let r = rig();
    r.spike_servers();
    // A spike panel holding the default brain's DB open (WAL), as `picture.py` does; it
    // closes it cleanly when it's ended.
    let ready = r.root().join("panel-ready");
    let script = format!(
        "import signal, sqlite3, sys, time\n\
         c = sqlite3.connect({db:?})\n\
         c.execute('SELECT count(*) FROM sessions').fetchall()\n\
         def bye(*_):\n    c.close()\n    sys.exit(0)\n\
         signal.signal(signal.SIGHUP, bye)\n\
         signal.signal(signal.SIGTERM, bye)\n\
         open({ready:?}, 'w').close()\n\
         while True:\n    time.sleep(1)\n",
        db = r.dbs()[0].display().to_string(),
        ready = ready.display().to_string(),
    );
    let file = r.root().join("panel.py");
    fs::write(&file, script).unwrap();
    let panel = r.spike_tmux(
        "default",
        &[
            "split-window",
            "-d",
            "-t",
            "moa:moa.0",
            "-P",
            "-F",
            "#{pane_id}",
            &format!("python3 {}", file.display()),
        ],
    );
    r.spike_tmux(
        "default",
        &["set", "-p", "-t", &panel, "@moa_panel", "plan"],
    );
    wait_for(LIMIT, || ready.exists().then_some(())).expect("the panel opened the DB");
    let pid: u32 = r
        .spike_tmux(
            "default",
            &["display-message", "-p", "-t", &panel, "#{pane_pid}"],
        )
        .parse()
        .unwrap();
    assert!(
        with_end(&r.dbs()[0], "-wal").exists(),
        "the panel holds no WAL"
    );
    let spot = agents(&r, "default");
    assert!(spot.iter().any(|a| a.panel == "agent"), "{spot:?}");
    // Step 6 can't register the services: the switch stops there.
    let services = if cfg!(target_os = "macos") {
        r.tb.paths().launch_agents_dir()
    } else {
        r.tb.paths().systemd_user_dir()
    };
    fs::create_dir_all(&services).unwrap();
    fs::set_permissions(&services, fs::Permissions::from_mode(0o500)).unwrap();
    let o = r.switch(&[]);
    fs::set_permissions(&services, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        out(&o).contains("step 6/9 failed: "),
        "{}{}",
        out(&o),
        err(&o)
    );
    assert_eq!(r.progress()["state"], "stopped");
    let listed = r.progress()["panels"].clone();
    assert!(
        listed
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["pane"] == panel.as_str()),
        "{listed}"
    );
    assert!(
        moa_platform::pid_alive(pid),
        "the panel was ended by the switch"
    );

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert!(!moa_platform::pid_alive(pid), "the panel still runs");
    // The agent in the spike's spot (moa never built its own cockpit) is out of it, the
    // same pane and process.
    let now = r.panes("default");
    for a in &spot {
        assert!(
            now.iter().any(|p| p.id == a.id && p.pid == a.pid),
            "{a:?} gone from {now:?}"
        );
    }
    // It closed the DB before it moved: nothing of it beside the frozen file.
    let frozen = with_end(&r.dbs()[0], &format!(".frozen-{}", stamp(&r)));
    assert!(frozen.exists());
    assert!(!with_end(&frozen, "-wal").exists(), "{stdout}");
    assert!(!with_end(&frozen, "-shm").exists(), "{stdout}");

    // The spike writes its new DB; a program that held the old one can't take its -wal.
    let c = Connection::open(&r.dbs()[0]).unwrap();
    c.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    c.execute("INSERT INTO events(kind, text) VALUES('ui', 'probe')", [])
        .unwrap();
    let seen = || {
        let o = Command::new("sqlite3")
            .arg(&r.dbs()[0])
            .arg("SELECT count(*) FROM events WHERE text = 'probe'")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    assert_eq!(seen(), "1");
    drop(c);
    assert_eq!(seen(), "1");
}

/// The report's sample: a fixture's full switch back, as the user sees it.
#[test]
fn the_way_back_is_logged() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let o: Output = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    let steps = step_lines(&stdout);
    assert_eq!(steps.len(), 6, "{stdout}");
    for (i, line) in steps.iter().enumerate() {
        assert!(line.starts_with(&format!("step {}/6: ", i + 1)), "{stdout}");
    }
    let log = fs::read_to_string(r.tb.paths().log_dir().join("switch.log")).unwrap();
    for line in &steps {
        assert!(log.contains(line), "{line:?} not in:\n{log}");
    }
    println!("{stdout}");
}

/// A switch stopped at step 6: the service folder can't be written, so no service is
/// registered and no moa starts, but the spike's setup is already off its servers.
fn stopped_at_step_6(r: &Rig) {
    let services = if cfg!(target_os = "macos") {
        r.tb.paths().launch_agents_dir()
    } else {
        r.tb.paths().systemd_user_dir()
    };
    fs::create_dir_all(&services).unwrap();
    fs::set_permissions(&services, fs::Permissions::from_mode(0o500)).unwrap();
    let o = r.switch(&[]);
    fs::set_permissions(&services, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        out(&o).contains("step 6/9 failed: "),
        "{}{}",
        out(&o),
        err(&o)
    );
    assert_eq!(r.progress()["state"], "stopped");
}

/// Critical 1: the spike's `layout apply` closes the first window named `moa` as its old
/// cockpit. An agent moved out of the cockpit under its title `moa`, or a tab of an agent's
/// already named `moa`, would be closed with it: both get another name, and every agent
/// keeps its pane and its process.
#[test]
fn no_agent_is_left_in_a_tab_named_moa() {
    let r = rig();
    r.spike_servers();
    let spot = r
        .panes("default")
        .into_iter()
        .find(|p| p.panel == "agent")
        .unwrap();
    r.spike_tmux(
        "default",
        &["set", "-p", "-t", &spot.id, "@moa_label", "● moa"],
    );
    let before: BTreeMap<&str, Vec<Pane>> = ["default", "work"].map(|b| (b, agents(&r, b))).into();
    stopped_at_step_6(&r);
    // The cockpit left with only panels and the agent: the console was closed meanwhile.
    let console = r.console("default");
    r.spike_tmux("default", &["kill-pane", "-t", &console.id]);
    // And a tab of an agent's named `moa` in the work brain.
    r.spike_tmux("work", &["rename-window", "-t", "moa:lamp", "moa"]);

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    for (b, was) in &before {
        let now = r.panes(b);
        for a in was {
            assert!(
                now.iter().any(|p| p.id == a.id && p.pid == a.pid),
                "{b}: {a:?} gone from {now:?}\n{stdout}"
            );
        }
        // Only the spike's new cockpit is named `moa`.
        let windows = r.spike_tmux(b, &["list-windows", "-t", "moa", "-F", "#{window_name}"]);
        assert_eq!(
            windows.lines().filter(|w| *w == "moa").count(),
            1,
            "{b}: {windows}"
        );
    }
    let windows = r.spike_tmux(
        "default",
        &["list-windows", "-t", "moa", "-F", "#{window_name}"],
    );
    assert!(windows.lines().any(|w| w == "moa (agent)"), "{windows}");
}

/// The state dir made read-only, so the flag can't be removed: step 4 fails.
fn flag_stuck(r: &Rig, stuck: bool) {
    let mode = if stuck { 0o500 } else { 0o700 };
    fs::set_permissions(r.tb.paths().state_dir(), fs::Permissions::from_mode(mode)).unwrap();
}

/// Important 1 and 6: a switch back from the middle of the import that stops at step 4 says
/// so to a new switch, and run again, never takes the old v1 brain it gave back for this
/// switch's half-made one.
#[test]
fn a_second_run_leaves_the_old_brain_it_gave_back() {
    let r = rig();
    r.spike_servers();
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let aside = wait_for(LOADED, || set_aside_done(&r, "work", &[""]).then_some(()));
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    fs::write(&work_db, b"half an import").unwrap();

    flag_stuck(&r, true);
    let o = r.back();
    flag_stuck(&r, false);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("step 4/6 failed: "), "{}", out(&o));
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    // A new switch can't start over a switch back that stopped part-way.
    let p = r.progress();
    assert_eq!(p["state"], "backing", "{p}");
    fs::remove_file(r.flag()).unwrap();
    let again = r.switch(&[]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        err(&again).contains("an earlier switch back stopped at step 4/6"),
        "{}",
        err(&again)
    );

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    assert_eq!(
        fs::read(stamp_dir(&r).join("work.unfinished.db")).unwrap(),
        b"half an import"
    );
    assert_eq!(r.progress()["state"], "undone");
}

/// Important 2: a brain the spike had no DB for at the freeze gets moa's export at its
/// path; a run again after a later step stopped never freezes that export.
#[test]
fn a_second_run_never_freezes_the_export() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let work = r.dbs()[1].clone();
    let away = r.root().join("work-spike.db");
    fs::rename(&work, &away).unwrap();
    flag_stuck(&r, true);
    let o = r.back();
    flag_stuck(&r, false);
    assert!(
        out(&o).contains("step 4/6 failed: "),
        "{}{}",
        out(&o),
        err(&o)
    );
    let export = fs::metadata(&work).expect("the export").ino();

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::metadata(&work).unwrap().ino(), export);
    let frozen = with_end(&work, &format!(".frozen-{}", stamp(&r)));
    assert!(!frozen.exists(), "the export was frozen");
}

/// Important 3: once moa ran, the spike's panels must be closed before a brain is frozen;
/// with no tmux to close them, switch back stops in step 1, before anything is renamed.
#[test]
fn no_tmux_stops_switch_back_before_the_freeze() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let spike = spike_files(&r);
    let mut cmd = r.back_command();
    cmd.env(
        "PATH",
        format!("{}:{}", r.guard().display(), r.root().join("bin").display()),
    );
    let o = ended(Owned::spawn(&mut cmd));
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(
        out(&o).contains("step 1/6 failed: there's no tmux on your PATH"),
        "{}",
        out(&o)
    );
    assert_eq!(spike_files(&r), spike);
    assert!(frozen_files(&r).is_empty());
    assert!(r.flag().exists());
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
}

/// `moa ls` on brain `b`, which starts its moa (the flag is up).
fn start_moa(r: &Rig, b: &str) {
    let o = ended_within(
        Command::new(MOA)
            .env_clear()
            .envs(r.tb.env())
            .env("PATH", r.path_env())
            .env("MOA_BRAIN", b)
            .arg("ls")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
        LOADED,
    );
    assert!(o.status.success(), "{b}: {}{}", out(&o), err(&o));
    assert!(r.tb.paths().socket(b).unwrap().exists(), "{b}: no moa");
}

/// Important 4: a moa found running counts as one that ran on its brain, whatever the
/// switch's step says. The default brain, imported, is frozen and written back (its moa may
/// have taken hooks); the work brain, whose import never finished, goes to the switch's
/// folder, said in a line.
#[test]
fn a_moa_found_running_counts_as_ran() {
    let r = rig();
    r.spike_servers();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let imported = wait_for(LOADED, || {
        (r.progress()["imported"] == json!(["default"])).then_some(())
    });
    assert!(imported.is_some(), "{}", r.progress());
    cut_short(switch);
    let spike_work = fs::metadata(&r.dbs()[1]).unwrap().ino();
    start_moa(&r, "default");
    start_moa(&r, "work");

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    for b in ["default", "work"] {
        assert!(
            !r.tb.paths().socket(b).unwrap().exists(),
            "{b}: moa still runs"
        );
    }
    let stamp = stamp(&r);
    assert!(
        with_end(&r.dbs()[0], &format!(".frozen-{stamp}")).exists(),
        "{stdout}"
    );
    assert!(r.dbs()[0].exists());
    assert_eq!(
        stdout
            .matches("a moa ran on the work brain before its import finished")
            .count(),
        1,
        "{stdout}"
    );
    assert!(stamp_dir(&r).join("work.ran-unfinished.db").exists());
    assert!(!r.tb.paths().db("work").exists());
    // The work brain's spike DB is the spike's own still (its panels, started again, write it).
    assert_eq!(fs::metadata(&r.dbs()[1]).unwrap().ino(), spike_work);
    assert!(!with_end(&r.dbs()[1], &format!(".frozen-{stamp}")).exists());
}

/// N1: a moa found running on an older v1 brain the switch never reached (cut short before
/// that brain's set-aside) leaves it where it is: only what this switch made is put away.
#[test]
fn an_older_brain_a_moa_ran_on_stays() {
    let r = rig();
    r.spike_servers();
    // An older v1 brain of work's, from an import long before this switch.
    let work_db = r.tb.paths().db("work");
    let o = ended(
        Command::new(MOA)
            .env_clear()
            .envs(r.tb.env())
            .env("PATH", r.path_env())
            .args([
                "adopt-spike",
                "--brain",
                "work",
                "--tz",
                moa_testkit::brain::TYPICAL_TZ,
            ])
            .arg("--from")
            .arg(&r.dbs()[1])
            .arg("--into")
            .arg(&work_db)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let c = Connection::open(&work_db).unwrap();
    c.execute(
        "UPDATE meta SET value = json_set(value, '$.at', 1) WHERE key = 'spike_import'",
        [],
    )
    .unwrap();
    drop(c);
    // Cut short in the default brain's import, before the work brain's set-aside.
    let (switch, _pause) = paused_switch(&r);
    cut_short(switch);
    assert!(r.progress()["set_aside"].as_array().unwrap().is_empty());
    start_moa(&r, "work");
    let older = fs::metadata(&work_db).unwrap().ino();

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert!(
        !r.tb.paths().socket("work").unwrap().exists(),
        "moa still runs"
    );
    assert_eq!(fs::metadata(&work_db).unwrap().ino(), older, "{stdout}");
    assert!(!stamp_dir(&r).join("work.ran-unfinished.db").exists());
    assert!(!stdout.contains("before its import finished"), "{stdout}");
}

/// A give-back cut short after the files beside the old DB came back, before the DB itself:
/// a run again finishes it, and the old brain is whole at its place.
#[test]
fn a_give_back_cut_short_is_finished() {
    let r = rig();
    r.spike_servers();
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    fs::write(with_end(&work_db, "-wal"), b"its log").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let aside = wait_for(LOADED, || {
        set_aside_done(&r, "work", &["", "-wal"]).then_some(())
    });
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    // What a give-back cut between the files beside the DB and the DB leaves.
    let pre = pre_switch(&r, "work");
    let id = file_id(&with_end(&pre, "-wal"));
    fs::write(
        stamp_dir(&r).join("work.given-back"),
        json!({ "files": { "-wal": id } }).to_string(),
    )
    .unwrap();
    fs::rename(with_end(&pre, "-wal"), with_end(&work_db, "-wal")).unwrap();

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    assert_eq!(fs::read(with_end(&work_db, "-wal")).unwrap(), b"its log");
    assert!(!pre.exists());
}

/// N4: the old v1 brains given back bring the old moa.toml back with them, also when a moa
/// was found running on a brain.
#[test]
fn the_old_moa_toml_comes_back_with_the_old_brains() {
    let r = rig();
    r.spike_servers();
    let old = "# an earlier moa.toml\n";
    fs::write(r.moa_toml(), old).unwrap();
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let aside = wait_for(LOADED, || set_aside_done(&r, "work", &[""]).then_some(()));
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    start_moa(&r, "default");

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    assert_eq!(fs::read_to_string(r.moa_toml()).unwrap(), old);
    assert!(stamp_dir(&r).join("moa.toml.switch").exists());
}

/// A give-back's mark proves which files it moved: a `-wal` at the place that the set-aside
/// never held (the user's, or a stray) is in the way, and the old DB stays aside, never put
/// next to a log that isn't its own.
#[test]
fn a_give_back_never_puts_the_old_db_beside_a_foreign_log() {
    let r = rig();
    r.spike_servers();
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let aside = wait_for(LOADED, || set_aside_done(&r, "work", &[""]).then_some(()));
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    let pre = pre_switch(&r, "work");
    // The mark of a give-back that began with no `-wal` aside; a `-wal` of someone else's at
    // the place.
    fs::write(
        stamp_dir(&r).join("work.given-back"),
        json!({ "files": {} }).to_string(),
    )
    .unwrap();
    fs::write(with_end(&work_db, "-wal"), b"not its log").unwrap();

    let o = r.back();
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(
        stdout.contains("the work brain's old moa.db can't be put back: moa.db-wal is in the way"),
        "{stdout}"
    );
    assert!(!work_db.exists(), "the old DB was put beside a foreign log");
    assert_eq!(fs::read(&pre).unwrap(), b"an older v1 brain");
    assert_eq!(
        fs::read(with_end(&work_db, "-wal")).unwrap(),
        b"not its log"
    );
    assert!(r.flag().exists());
}

/// F1: a set-aside cut after the old `moa.db` moved and before its `-wal` did leaves the
/// brain split. Its mark, written before anything moved, proves the `-wal` at the place the
/// brain's own: switch back puts the brain back whole.
#[test]
fn a_cut_set_aside_rejoins() {
    let r = rig();
    r.spike_servers();
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    fs::write(with_end(&work_db, "-wal"), b"its log").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let pre = || pre_switch(&r, "work");
    let aside = wait_for(LOADED, || {
        (pre().exists() && with_end(&pre(), "-wal").exists()).then_some(())
    });
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    // As a cut between the two moves leaves it: the DB aside, its log still at its place.
    fs::rename(with_end(&pre(), "-wal"), with_end(&work_db, "-wal")).unwrap();

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    assert_eq!(fs::read(with_end(&work_db, "-wal")).unwrap(), b"its log");
    assert!(!pre().exists());
}

/// F2: an undo that couldn't put something back (here moa.toml, in a folder made read-only
/// while the switch ran) leaves the switch `stopped`: the next switch refuses, and switch
/// back puts back the rest.
#[test]
fn a_failed_undo_leaves_the_switch_for_switch_back() {
    let r = rig();
    r.spike_servers();
    let old = "# an earlier moa.toml\n";
    fs::write(r.moa_toml(), old).unwrap();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];
    let work = r.tb.paths().brain_dir("work");
    fs::set_permissions(&work, fs::Permissions::from_mode(0o500)).unwrap();
    let config = r.tb.paths().config_dir();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let second = wait_for(LOADED, || {
        (r.progress()["imported"] == json!(["default"])).then_some(())
    });
    assert!(second.is_some(), "{}", r.progress());
    fs::set_permissions(&config, fs::Permissions::from_mode(0o500)).unwrap();
    assert!(release(&pause, &mut switch), "the work import never paused");
    let o = ended(switch);
    fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&work, fs::Permissions::from_mode(0o700)).unwrap();
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(stdout.contains("moa.toml couldn't be removed"), "{stdout}");
    assert!(
        err(&o).contains("moa switch back puts back the rest"),
        "{}",
        err(&o)
    );
    assert_eq!(r.progress()["state"], "stopped", "{}", r.progress());

    let again = r.switch(&[]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        err(&again).contains("an earlier switch stopped at step 5/9; run moa switch back first"),
        "{}",
        err(&again)
    );

    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::read_to_string(r.moa_toml()).unwrap(), old);
    let baks: Vec<_> = fs::read_dir(&config)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-"))
        .collect();
    assert!(baks.is_empty(), "{baks:?}");
    assert!(r.v1_dbs().is_empty(), "{:?}", r.v1_dbs());
    for (b, before) in &consoles {
        assert_eq!(r.console(b).start, before.start, "{b}");
    }
    assert!(!r.flag().exists());
    assert_eq!(r.progress()["state"], "undone");
}

/// A switch cut short in its import, with progress saying step 5 copied the spike's scope
/// file to `default.md` where there was none, and `default.md` as given.
fn cut_with_a_scope_copy(r: &Rig, text: Option<&str>) -> PathBuf {
    let (switch, _pause) = paused_switch(r);
    cut_short(switch);
    let scope = r.root().join(".config/moa/default.md");
    let spike_scope = fs::read_to_string(r.spike.join("master-chat/private-scope.md")).unwrap();
    fs::write(&scope, text.unwrap_or(&spike_scope)).unwrap();
    let switch_dir = r.tb.paths().data_dir().join("switch");
    let file = switch_dir.join(stamp(r)).join("progress");
    let mut p: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    p["scope_copy"] = json!(scope);
    fs::write(&file, p.to_string()).unwrap();
    scope
}

/// F4: the `default.md` the switch copied where none was goes again, while it is the spike's
/// scope text still.
#[test]
fn the_scope_copy_the_switch_made_is_taken_back() {
    let r = rig();
    r.spike_servers();
    let scope = cut_with_a_scope_copy(&r, None);
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(!scope.exists(), "{}", out(&o));
    assert!(stamp_dir(&r).join("default.md.switch").exists());
}

/// A scope copy cut short before step 6 (not the spike's text) is the switch's still: it
/// goes to the switch's folder as it is, never deleted.
#[test]
fn a_cut_scope_copy_is_moved_away() {
    let r = rig();
    r.spike_servers();
    let scope = cut_with_a_scope_copy(&r, Some("half a co"));
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(!scope.exists(), "{}", out(&o));
    assert_eq!(
        fs::read_to_string(stamp_dir(&r).join("default.md.switch")).unwrap(),
        "half a co"
    );
}

/// After a full switch, the `default.md` step 5 copied goes while it is the spike's text;
/// one edited since is the user's, and stays.
#[test]
fn after_a_full_switch_only_an_unedited_scope_copy_goes() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    let scope = r.root().join(".config/moa/default.md");
    assert!(scope.exists());
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(!scope.exists(), "{}", out(&o));
    assert!(stamp_dir(&r).join("default.md.switch").exists());

    let r = rig();
    r.spike_servers();
    switched(&r);
    fs::write(scope_of(&r), "what I wrote since\n").unwrap();
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(
        fs::read_to_string(scope_of(&r)).unwrap(),
        "what I wrote since\n"
    );
}

fn scope_of(r: &Rig) -> PathBuf {
    r.root().join(".config/moa/default.md")
}

/// A file's id as the marks record it.
fn file_id(p: &Path) -> serde_json::Value {
    let m = fs::symlink_metadata(p).unwrap();
    json!({
        "dev": m.dev(),
        "ino": m.ino(),
        "len": m.len(),
        "mtime_ns": m.mtime() * 1_000_000_000 + m.mtime_nsec(),
    })
}

/// A mark proves a file by more than its inode: the `-wal` at the place, the very inode the
/// set-aside marked but touched since, is in the way; put back as it was, the brain rejoins.
#[test]
fn a_touched_file_is_not_proven() {
    let r = rig();
    r.spike_servers();
    let work_db = r.tb.paths().db("work");
    fs::write(&work_db, b"an older v1 brain").unwrap();
    fs::write(with_end(&work_db, "-wal"), b"its log").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let pre = || pre_switch(&r, "work");
    let aside = wait_for(LOADED, || {
        (pre().exists() && with_end(&pre(), "-wal").exists()).then_some(())
    });
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    let wal = with_end(&work_db, "-wal");
    fs::rename(with_end(&pre(), "-wal"), &wal).unwrap();
    let was = fs::metadata(&wal).unwrap().modified().unwrap();
    let f = fs::File::options().write(true).open(&wal).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
        .unwrap();

    let o = r.back();
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(
        stdout.contains("the work brain's old moa.db can't be put back: moa.db-wal is in the way"),
        "{stdout}"
    );
    assert!(!work_db.exists());
    assert!(pre().exists());

    f.set_modified(was).unwrap();
    drop(f);
    let o = r.back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(fs::read(&work_db).unwrap(), b"an older v1 brain");
    assert_eq!(fs::read(&wal).unwrap(), b"its log");
}

/// One brain's stray file stops that brain only: the default brain's place holds a file no
/// mark proves, so its old DB stays aside; the work brain's is still given back, and the
/// step fails, naming the default brain's.
#[test]
fn one_stray_file_stops_one_brain() {
    let r = rig();
    r.spike_servers();
    let default_db = r.tb.paths().db("default");
    let work_db = r.tb.paths().db("work");
    fs::create_dir_all(default_db.parent().unwrap()).unwrap();
    fs::write(&default_db, b"an older default brain").unwrap();
    fs::write(&work_db, b"an older work brain").unwrap();
    let (mut switch, pause) = paused_switch(&r);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    let pre = |b: &str| pre_switch(&r, b);
    let aside = wait_for(LOADED, || pre("work").exists().then_some(()));
    assert!(aside.is_some(), "{}", r.progress());
    cut_short(switch);
    assert!(pre("default").exists());
    // The default brain's place: its import gone (so nothing of this switch's is put away
    // there), and a file of no one's.
    for end in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(with_end(&default_db, end));
    }
    fs::write(with_end(&default_db, "-shm"), b"").unwrap();

    let o = r.back();
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(
        stdout
            .contains("the default brain's old moa.db can't be put back: moa.db-shm is in the way"),
        "{stdout}"
    );
    assert_eq!(fs::read(&work_db).unwrap(), b"an older work brain");
    assert!(!pre("work").exists());
    assert_eq!(fs::read(pre("default")).unwrap(), b"an older default brain");
    assert!(r.flag().exists());
}

/// Where the switch sets brain `b`'s old v1 brain aside: `backups/pre-switch-<stamp>.db`.
fn pre_switch(r: &Rig, b: &str) -> PathBuf {
    r.tb.paths()
        .backups(b)
        .join(format!("pre-switch-{}.db", stamp(r)))
}

/// Whether the switch has moved brain `b`'s old v1 files (`ends` of its `moa.db`) aside: the
/// moves are in its progress before they happen, so the files themselves are what tells.
/// Once they are, the next import waits in its `pause_for_tests`, before it claims a file.
fn set_aside_done(r: &Rig, b: &str, ends: &[&str]) -> bool {
    if r.progress()["stamp"].as_str().is_none() {
        return false;
    }
    let pre = pre_switch(r, b);
    let db = r.tb.paths().db(b);
    ends.iter()
        .all(|end| with_end(&pre, end).exists() && !with_end(&db, end).exists())
}

/// A stale hook proves nothing: the server keeps a `@moa_wake` hook from before, and the
/// spike's tmux.conf (the test root's copy) can't be read at all. Step 6 clears the spike's
/// setup first, so nothing of the file is there after it, and it fails with tmux's message.
#[test]
fn a_stale_hook_proves_no_spike_setup() {
    let r = rig();
    r.spike_servers();
    switched(&r);
    r.spike_tmux(
        "default",
        &[
            "set-hook",
            "-g",
            "client-attached[0]",
            "run-shell -b 'touch #{@moa_wake}'",
        ],
    );
    assert!(
        r.spike_tmux("default", &["show-hooks", "-g"])
            .contains("@moa_wake")
    );
    fs::write(r.spike.join("moa-proto/tmux.conf"), "if-shell {\n").unwrap();

    let o = r.back();
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(
        stdout.contains(
            "step 6/6 failed: the spike's setup couldn't be put back on the default brain's \
             terminal server: "
        ),
        "{stdout}"
    );
}

/// The rig owns every child it spawns: a test that panics while its switch waits at the
/// import's pause (here in a thread of its own) leaves no switch running.
#[test]
fn a_test_that_panics_leaves_no_switch_behind() {
    let r = rig();
    r.spike_servers();
    let (tx, rx) = std::sync::mpsc::channel();
    let failed = std::thread::scope(|s| {
        s.spawn(|| {
            let (switch, _pause) = paused_switch(&r);
            tx.send(switch.id()).unwrap();
            panic!("a test failing while its switch waits");
        })
        .join()
    });
    assert!(failed.is_err());
    let pid = rx.recv().unwrap();
    // Gone when no process has the pid. A pid in use counts as alive only if it's still this
    // test's switch (a pid can be given out again); with no `ps` (the flake's build sandbox
    // has none), a pid in use counts as alive.
    let in_use = Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    if in_use {
        let command = Command::new("ps")
            .args(["-o", "command=", "-p", &pid.to_string()])
            .output()
            .map_or_else(|_| "(no ps to say what it runs)".into(), |o| out(&o));
        let ours = command.starts_with("(no ps")
            || (command.contains("moa") && command.contains(&*r.root().to_string_lossy()));
        assert!(!ours, "the switch {pid} still runs: {command}");
    }
}

/// The test pause can't be missed or taken by the wrong pause: both of a switch's pauses let
/// go before the switch even starts (the release seen before the pause is reached, the
/// interleaving that hung a FIFO's reader), and then two releases back to back; each switch
/// goes through its nine steps.
#[test]
fn a_release_is_never_missed() {
    let r = rig();
    r.spike_servers();
    let base = pause::fresh(r.root());
    fs::write(with_end(&base, ".released"), "released\nreleased\n").unwrap();
    let mut cmd = r.command(&[]);
    cmd.env("MOA_TEST_OFFLINE_PAUSE", &base);
    let o = ended_within(Owned::spawn(&mut cmd), LOADED);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(step_lines(&out(&o)).len(), 9, "{}", out(&o));
    let paused = fs::read_to_string(with_end(&base, ".paused")).unwrap();
    assert_eq!(paused.lines().count(), 2, "{paused}");
}

/// A brain's server with no agent on it, only the spike's panels (which the switch's step 7
/// closes for moa's): once moa's daemons stop, nothing of moa's or an agent's keeps it up.
/// Its going is no failure; the spike's own server and cockpit come back for that brain.
#[test]
fn a_server_with_no_agent_gets_the_spikes_cockpit_back() {
    let r = rig();
    r.spike_servers();
    r.spike_tmux("work", &["kill-window", "-t", "moa:lamp"]);
    assert!(agents(&r, "work").is_empty(), "{:?}", r.panes("work"));
    switched(&r);

    let o = r.back();
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert!(stdout.contains(BACK), "{stdout}");
    for b in ["default", "work"] {
        assert!(
            r.panes(b).iter().any(|p| p.panel == "console"),
            "{b}: no console in {:?}\n{stdout}",
            r.panes(b)
        );
        assert!(views(&r, b).is_empty(), "{b}: {:?}", views(&r, b));
        // The tab that kept the server up became the spike's cockpit: one tab named `moa`.
        let windows = r.spike_tmux(b, &["list-windows", "-t", "moa", "-F", "#{window_name}"]);
        assert_eq!(
            windows.lines().filter(|w| *w == "moa").count(),
            1,
            "{b}: {windows}"
        );
    }
}
