//! `moa switch` (L6): the preflight, then the nine steps, each logged, the first five undone
//! when one of them fails.
//!
//! Each test copies the repo's spike into a TempBrain root (`HOME` and `MOA_ROOT`), at
//! `<root>/private/master-of-agents/spike`, and never runs its code. The spike's brains are
//! Typical fixtures: the default brain in the spike's own folder and `work` under
//! `~/.local/share/moa`. Their terminal servers are sandbox servers made to look like the
//! spike's: started by their real names (`-L moa`, `-L moa-work`) in the sandbox's own folder
//! with the copied spike's `tmux.conf`, their panels tagged `@moa_panel`, and their agents
//! fake (`sleep`). The full spike is the rehearsal's (Task 14).
//!
//! The real switch is never run: every run is under the test's /tmp root.

mod switch_rig;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use moa_testkit::{Scenario, SpikeFixture, ids, wait_for};
use rusqlite::Connection;
use serde_json::json;
use switch_rig::*;

/// Every refusal of the preflight's is one line, and changes nothing.
#[test]
fn the_preflight_refuses_before_anything_changes() {
    let r = rig();
    let paths = r.tb.paths();
    let refused = |more: &[&OsStr], want: &str| {
        let before = r.tree();
        let o = r.switch(more);
        assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
        let stderr = err(&o);
        let lines: Vec<&str> = stderr
            .lines()
            .filter_map(|l| l.strip_prefix("the switch can't start: "))
            .collect();
        assert_eq!(lines, [want], "{stderr}");
        assert!(step_lines(&out(&o)).is_empty(), "{}", out(&o));
        assert_eq!(r.tree(), before, "{}", err(&o));
    };

    // The flag already there.
    fs::create_dir_all(paths.state_dir()).unwrap();
    fs::write(paths.live_flag(), "/tmp/nowhere/moa\n").unwrap();
    refused(&[], "moa is already switched over; moa switch back first");
    fs::remove_file(paths.live_flag()).unwrap();

    // A v1 moa running on the default brain.
    fs::create_dir_all(paths.run_dir()).unwrap();
    let lock = moa_platform::try_hold(paths.open_lock("default", true).unwrap())
        .unwrap()
        .expect("the lock is free");
    refused(
        &[],
        "the default brain's moa is running; stop it first with: moa shutdown --brain default",
    );
    drop(lock);

    // An exe in the Nix store (never looked at: only its path counts).
    refused(
        &[
            OsStr::new("--exe"),
            OsStr::new("/nix/store/0000-moa/bin/moa"),
        ],
        "that moa is a Nix store path that changes on upgrade; run it from your profile \
         (~/.nix-profile/bin/moa) or pass --exe",
    );

    // An exe of another build than the switch's own: its daemons would be another install's.
    let other = r.root().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::copy(MOA, other.join("moa")).unwrap();
    std::os::unix::fs::symlink(other.join("moa"), other.join("moactl")).unwrap();
    refused(
        &[OsStr::new("--exe"), other.join("moa").as_os_str()],
        "the moa at ~/other/moa is another build than this one; run the switch with that moa, \
         or pass --exe with this one's path",
    );
    fs::remove_dir_all(&other).unwrap();

    // No moactl beside the exe.
    fs::remove_file(r.root().join("bin/moactl")).unwrap();
    refused(&[], "put a moactl link beside ~/bin/moa first");
}

/// Review Focus 4: an account string with no store stops the switch in its preflight.
#[test]
fn an_unknown_account_stops_the_switch_before_step_1() {
    let r = rig();
    r.spike_servers();
    fs::remove_dir(r.root().join(".codex")).unwrap();
    let before = r.tree();
    let console = r.console("default");
    let o = r.switch(&[]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(
        err(&o).contains("the switch can't start: codex has no folder moa can find"),
        "{}",
        err(&o)
    );
    assert!(step_lines(&out(&o)).is_empty(), "{}", out(&o));
    assert_eq!(r.tree(), before);
    assert_eq!(r.console("default"), console);
}

#[test]
fn a_thinking_console_stops_at_step_2() {
    let r = rig();
    r.spike_server("default", THINKING);
    r.spike_server("work", CONSOLE);
    let console = r.console("default");
    // The console has drawn its line.
    wait_for(LIMIT, || {
        r.spike_tmux("default", &["capture-pane", "-p", "-t", &console.id])
            .contains("moa is thinking")
            .then_some(())
    })
    .expect("the console shows it's thinking");

    let o = r.switch(&[]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(
        out(&o).contains("step 2/9: moa is in the middle of a turn; try again when it's done\n"),
        "{}",
        out(&o)
    );
    assert!(!r.flag().exists());
    assert!(!r.moa_toml().exists());
    assert!(out(&o).contains("you can remove them"), "{}", out(&o));
    // Nothing was changed: the switch isn't remembered as the last one; its own progress
    // says it was undone.
    let switch = r.tb.paths().data_dir().join("switch");
    assert!(!switch.join("current").exists());
    let stamp = fs::read_dir(&switch)
        .unwrap()
        .flatten()
        .find(|e| e.path().is_dir())
        .unwrap()
        .path();
    let progress: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(stamp.join("progress")).unwrap()).unwrap();
    assert_eq!(progress["state"], "undone");
    assert_eq!(r.console("default"), console, "the console was touched");
    assert!(r.v1_dbs().is_empty());
}

#[test]
fn an_ask_in_flight_stops_at_step_2() {
    let r = rig_with_asks();
    settle_asks(&r.dbs()[1]);
    r.spike_servers();
    let o = r.switch(&[]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(
        out(&o).contains(
            "step 2/9: 2 asks between agents are still waiting; try again when they're answered\n"
        ),
        "{}",
        out(&o)
    );
    assert!(!r.flag().exists());
    assert!(!r.moa_toml().exists());
    // Step 2 never writes the spike's asks.
    let c = Connection::open(&r.dbs()[0]).unwrap();
    let waiting: i64 = c
        .query_row(
            "SELECT count(*) FROM asks WHERE status IN ('pending', 'sent', 'received')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(waiting, 2);
}

/// What a failed import leaves: no flag, no moa.toml, no v1 DB, and the spike's console
/// running its own command again.
fn assert_undone(r: &Rig, o: &Output, consoles: &[(&str, Pane)], old_toml: Option<&str>) {
    assert_eq!(o.status.code(), Some(1), "{}{}", out(o), err(o));
    let stdout = out(o);
    assert!(stdout.contains("step 5/9 failed: "), "{stdout}");
    assert!(!stdout.contains("step 6/9"), "{stdout}");
    assert!(!r.flag().exists(), "{stdout}");
    assert_eq!(
        fs::read_to_string(r.moa_toml()).ok().as_deref(),
        old_toml,
        "{stdout}"
    );
    let baks: Vec<_> = fs::read_dir(r.tb.paths().config_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".bak-"))
        .collect();
    assert!(baks.is_empty(), "{baks:?}");
    assert!(r.v1_dbs().is_empty(), "{:?}", r.v1_dbs());
    assert!(!r.root().join(".config/moa/default.md").exists());
    let progress = r.progress();
    assert_eq!(progress["state"], "undone", "{progress}");
    assert_eq!(progress["step"], 5, "{progress}");
    let stamp = progress["stamp"].as_str().unwrap();
    let dir = r.tb.paths().data_dir().join("switch").join(stamp);
    for (b, before) in consoles {
        let now = r.console(b);
        assert_eq!(now.start, before.start, "{stdout}");
        assert_eq!(now.id, before.id);
        assert_ne!(now.pid, before.pid, "the console wasn't stopped");
        // Its command was kept before the stop; the pane's copy goes once it runs again.
        let name = format!("console-{b}-{}.cmd", now.id.trim_start_matches('%'));
        let kept = fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(kept, before.start);
        let option = r.spike_tmux(
            b,
            &["show-options", "-pqv", "-t", &now.id, "@moa_switch_start"],
        );
        assert_eq!(option, "", "{b}");
    }
    // The backups stay, and the line says where.
    let switch = r.tb.paths().data_dir().join("switch");
    assert_eq!(stamp_dirs(&switch), 1);
    assert!(stdout.contains("~/.local/share/moa/switch/"), "{stdout}");
}

/// Steps 1–4 pass; step 5's import can't make the default brain's `moa.db` in its folder
/// (made read-only), and steps 5 to 3 are undone.
#[test]
fn a_failed_import_undoes_steps_3_to_5() {
    let r = rig();
    r.spike_servers();
    let folder = r.tb.paths().brain_dir("default");
    fs::create_dir_all(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];
    // A moa.toml from before (a switch back left it): moved aside at step 3, put back.
    let old = "# an earlier moa.toml\n";
    fs::write(r.moa_toml(), old).unwrap();

    let o = r.switch(&[]);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        out(&o).contains("step 5/9 failed: the default brain couldn't be imported"),
        "{}",
        out(&o)
    );
    assert!(out(&o).contains("put the old moa.toml back"), "{}", out(&o));
    assert_undone(&r, &o, &consoles, Some(old));
}

/// The second brain's import fails once the first is in: the first brain's DB is removed
/// again with the rest. A hook the spike forwarded meanwhile is kept with the backups, never
/// left in the spool for a later switch to drain.
#[test]
fn a_failed_second_import_removes_the_first() {
    let r = rig();
    r.spike_servers();
    let folder = r.tb.paths().brain_dir("work");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];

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
    forwarded_stop(&r, &r.dbs()[1], ids::S1_WORKING);
    let spool = r.tb.paths().spool("work");
    let held = fs::read(&spool).expect("the work brain's spool");
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    assert!(release(&pause, &mut switch), "the work import never paused");
    let o = ended(switch);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(!spool.exists(), "{}", out(&o));
    let switch_dir = r.tb.paths().data_dir().join("switch");
    let stamp = switch_dir.join(r.progress()["stamp"].as_str().unwrap());
    assert_eq!(fs::read(stamp.join("work.spool.jsonl")).unwrap(), held);
    assert!(
        out(&o).contains("step 5/9 failed: the work brain couldn't be imported"),
        "{}",
        out(&o)
    );
    assert_undone(&r, &o, &consoles, None);
}

/// Review Focus 1: a hook fired once the flag is set and before the daemon runs spools to
/// the right brain, is drained once, and updates its session.
#[test]
fn a_hook_between_the_flag_and_the_daemon_lands_once() {
    let r = rig();
    r.spike_servers();
    let pause = pause::fresh(r.root());
    let mut cmd = r.command(&[]);
    cmd.env("MOA_TEST_OFFLINE_PAUSE", &pause);
    let mut switch = Owned::spawn(&mut cmd);

    // Paused in the default brain's import: the flag and moa.toml are written, the work
    // brain isn't imported yet and no moa runs.
    let paused = wait_for(LIMIT, || {
        if r.flag().exists() && r.moa_toml().exists() {
            Some(true)
        } else {
            switch.try_wait().unwrap().map(|_| false)
        }
    });
    assert_eq!(paused, Some(true), "the switch never set the flag");
    let spool = r.tb.paths().spool("work");
    let since = now_ms();
    forwarded_stop(&r, &r.dbs()[1], ids::S1_WORKING);
    let held = fs::read_to_string(&spool).expect("the work brain's spool");
    assert_eq!(held.lines().count(), 1, "{held}");
    assert!(!r.tb.paths().db("work").exists());
    assert!(!r.tb.paths().socket("work").unwrap().exists());

    // The default brain's import, then the work brain's.
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    assert!(release(&pause, &mut switch), "the work import never paused");
    let o = ended(switch);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));

    let conv = ids::S1_WORKING;
    let ended_turns = format!(
        "select count(*) from events where conversation_id = '{conv}' \
         and kind = 'turn.ended' and at >= {since}"
    );
    let landed = wait_for(LIMIT, || {
        (r.sql("work", &ended_turns) == ["1"]).then_some(())
    });
    assert!(landed.is_some(), "{:?}", r.sql("work", &ended_turns));
    let activity = format!(
        "select activity from sessions where id = \
         (select session_id from conversations where conversation_id = '{conv}')"
    );
    assert_eq!(r.sql("work", &activity), ["idle"]);
    // Drained once: a second look finds the same one event.
    assert_eq!(r.sql("work", &ended_turns), ["1"]);
}

/// Step 6 takes the spike's hooks and keys off its servers before moa's own go on, and the
/// spike launcher's environment: `brain.sh`'s, and what the brain's `.env` set. The user's
/// own stays.
#[test]
fn step_6_cleans_the_spikes_tmux_setup() {
    let r = rig();
    r.spike_servers();
    // A spike panel that carries a session of moa's: step 7 leaves it (call 16).
    let bound = r.spike_tmux(
        "default",
        &[
            "split-window",
            "-d",
            "-t",
            "moa:lamp",
            "-P",
            "-F",
            "#{pane_id}",
            TREE,
        ],
    );
    r.spike_tmux(
        "default",
        &["set", "-p", "-t", &bound, "@moa_panel", "plan"],
    );
    r.spike_tmux(
        "default",
        &["set", "-p", "-t", &bound, "@moa_session", "s-bound"],
    );
    assert!(
        r.spike_tmux("default", &["list-keys", "-T", "moa"])
            .contains("F12")
    );
    r.as_launched();
    assert_eq!(r.spike_env("default").len(), SPIKE_ENV.len());
    assert!(
        r.spike_env("work")
            .iter()
            .any(|l| l == "MOA_ACCOUNT=acct-a")
    );
    r.spike_tmux("default", &["set-environment", "-g", "MOA_MINE", "1"]);
    let o = r.switch(&[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert!(
        r.panes("default").iter().any(|p| p.id == bound),
        "a panel with a session was closed"
    );
    for b in ["default", "work"] {
        // The spike's environment is gone from the server, so no new tab inherits it.
        assert_eq!(r.spike_env(b), Vec::<String>::new(), "{b}");
        if b == "default" {
            let env = r.spike_tmux(b, &["show-environment", "-g"]);
            assert!(env.lines().any(|l| l == "MOA_MINE=1"), "{env}");
        }
        let hooks = r.spike_tmux(b, &["show-hooks", "-g"]);
        assert!(!hooks.contains("@moa_wake"), "{b}: {hooks}");
        let keys = r.spike_tmux(b, &["list-keys"]);
        assert!(!keys.contains("moa-proto"), "{b}: {keys}");
        let table = r.spike_tmux(b, &["list-keys", "-T", "moa"]);
        assert!(!table.is_empty(), "{b}: moa's own keys are missing");
        assert!(
            !table.contains("F12"),
            "{b}: the spike's own key is still there"
        );
        let options = r.spike_tmux(b, &["show-options", "-g"]);
        assert!(!options.contains("@moa_wake"), "{b}: {options}");
        assert!(!options.contains("1 working"), "{b}: {options}");
        // v1's keys reach the daemon, as no spike key does.
        assert!(table.contains("@moa_ctl"), "{b}: {table}");
    }
}

/// Review Focus 3: a switch run again says so in one line, and imports nothing over what's
/// there.
#[test]
fn a_second_switch_says_switch_back_first() {
    let r = rig();
    r.spike_servers();
    let o = r.switch(&[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let toml = fs::read(r.moa_toml()).unwrap();
    use std::os::unix::fs::MetadataExt;
    let inodes: Vec<u64> = ["default", "work"]
        .iter()
        .map(|b| fs::metadata(r.tb.paths().db(b)).unwrap().ino())
        .collect();

    let o = r.switch(&[]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    let stderr = err(&o);
    let lines: Vec<&str> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("the switch can't start: "))
        .collect();
    assert_eq!(
        lines,
        ["moa is already switched over; moa switch back first"],
        "{stderr}"
    );
    assert!(step_lines(&out(&o)).is_empty(), "{}", out(&o));
    assert_eq!(fs::read(r.moa_toml()).unwrap(), toml);
    let now: Vec<u64> = ["default", "work"]
        .iter()
        .map(|b| fs::metadata(r.tb.paths().db(b)).unwrap().ino())
        .collect();
    assert_eq!(now, inodes);
    let switch = r.tb.paths().data_dir().join("switch");
    assert_eq!(stamp_dirs(&switch), 1);
    for b in ["default", "work"] {
        let backups = r.tb.paths().backups(b);
        let set_aside = fs::read_dir(&backups)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("pre-switch-"));
        assert!(!set_aside, "{b}");
    }
}

/// Nine `step N/9` lines on stdout and in `switch.log`, in order and contents-free; the
/// spike's agents keep their panes and processes, and its panels are gone.
#[test]
fn the_steps_are_logged() {
    let r = rig();
    r.spike_servers();
    let agents: BTreeMap<&str, Vec<Pane>> = ["default", "work"]
        .into_iter()
        .map(|b| {
            let agents = r
                .panes(b)
                .into_iter()
                .filter(|p| p.panel.is_empty() || p.panel == "agent")
                .collect();
            (b, agents)
        })
        .collect();
    let panels: Vec<String> = r
        .panes("default")
        .into_iter()
        .filter(|p| !p.panel.is_empty() && p.panel != "agent")
        .map(|p| p.id)
        .collect();

    let o = r.switch(&[]);
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    let steps = step_lines(&stdout);
    assert_eq!(steps.len(), 9, "{stdout}");
    for (i, line) in steps.iter().enumerate() {
        assert!(line.starts_with(&format!("step {}/9: ", i + 1)), "{stdout}");
    }
    let log = fs::read_to_string(r.tb.paths().log_dir().join("switch.log")).unwrap();
    for line in &steps {
        assert!(log.contains(line), "{line:?} not in:\n{log}");
    }
    // What the steps say holds no record of the spike's; moa.toml, printed first, isn't
    // a step's.
    let said: String = stdout
        .lines()
        .filter(|l| l.starts_with("step ") || l.starts_with("  "))
        .collect::<Vec<_>>()
        .join("\n");
    for token in SpikeFixture::brain(Scenario::Typical).tokens() {
        assert!(!said.contains(&token), "{token:?} in:\n{said}");
        assert!(!log.contains(&token), "{token:?} in:\n{log}");
    }
    assert!(
        stdout.contains("the next agent turn updates its state"),
        "{stdout}"
    );

    // Every agent is where it was, the same process; the spike's panels are gone.
    for (b, before) in &agents {
        let now = r.panes(b);
        for a in before {
            assert!(
                now.iter().any(|p| p.id == a.id && p.pid == a.pid),
                "{b}: {a:?} gone from {now:?}"
            );
        }
    }
    let now = r.panes("default");
    for panel in &panels {
        assert!(
            !now.iter().any(|p| &p.id == panel),
            "{panel} is still there"
        );
    }
    let progress = r.progress();
    assert_eq!(progress["state"], "done", "{progress}");
    assert_eq!(progress["step"], 9, "{progress}");
    assert_eq!(
        progress["imported"],
        json!(["default", "work"]),
        "{progress}"
    );
    assert!(log.contains("switched: run moa"), "{log}");
    // The flag names the stable moa; the scope file is copied, not moved.
    let flag = fs::read_to_string(r.flag()).unwrap();
    assert_eq!(flag, format!("{}\n", r.root().join("bin/moa").display()));
    assert!(r.spike.join("master-chat/private-scope.md").exists());
    assert_eq!(
        fs::read(r.root().join(".config/moa/default.md")).unwrap(),
        fs::read(r.spike.join("master-chat/private-scope.md")).unwrap()
    );
}

/// L6, fix round 1: from the flag to the end of the import every brain is held, so an
/// agent's `moactl`, forwarded to v1 by the spike's own `moactl`, starts no moa there.
#[test]
fn a_moactl_between_the_flag_and_the_import_starts_no_moa() {
    let r = rig();
    r.spike_servers();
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

    // The default brain's import is paused; the work brain's hasn't begun. An agent's
    // `moactl ls`, through the copied spike's forwarder, on the brain no import holds yet:
    // only the lock taken before the flag keeps it. (One run: each forwarded `moactl` waits
    // out its moa's start.)
    {
        let b = "work";
        // It waits out its moa's start (which finds the brain held): a loaded runner's time.
        let o = ended_within(
            Command::new(r.spike.join("moa-proto/moactl"))
                .env_clear()
                .envs(r.tb.env())
                .env("MOA_BRAIN", b)
                .arg("ls")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
            LOADED,
        );
        assert!(!o.status.success(), "{b}: {}{}", out(&o), err(&o));
        // moa's own refusal, past the forwarder and the command line.
        assert!(!err(&o).contains("Usage:"), "{b}: {}", err(&o));
        assert!(err(&o).contains("moa"), "{b}: {}", err(&o));
        assert!(
            !r.tb.paths().socket(b).unwrap().exists(),
            "{b}: a moa started"
        );
        assert!(!r.tb.paths().db(b).exists(), "{b}: a brain was made");
    }

    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    assert!(release(&pause, &mut switch), "the work import never paused");
    // The rest of the switch starts both brains' daemons: a loaded runner's time.
    let o = ended_within(switch, LOADED);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(step_lines(&out(&o)).len(), 9, "{}", out(&o));
}

/// A step past 5 that fails (here step 9: an agent's pane closed while the switch ran) is
/// left to `moa switch back`: nothing is undone, the progress says where it stopped, the
/// stopped consoles' commands are kept, and a switch run again after the flag is gone says
/// to switch back first.
#[test]
fn a_failure_after_step_5_is_left_to_switch_back() {
    let r = rig();
    r.spike_servers();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];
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
    r.spike_tmux("work", &["kill-window", "-t", "moa:lamp"]);
    assert!(
        release(&pause, &mut switch),
        "the default import never paused"
    );
    assert!(release(&pause, &mut switch), "the work import never paused");

    let o = ended(switch);
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    let failed = step_lines(&stdout)
        .into_iter()
        .find(|l| l.contains(" failed: "))
        .unwrap_or_else(|| panic!("no failed step in:\n{stdout}"))
        .to_string();
    let n: u8 = failed["step ".len()..failed.find('/').unwrap()]
        .parse()
        .unwrap();
    assert_eq!(n, 9, "{stdout}");
    assert!(failed.contains("isn't where it was"), "{stdout}");
    assert!(stdout.contains("moa switch back undoes it"), "{stdout}");
    assert!(!stdout.contains("undo of step"), "{stdout}");
    assert!(r.flag().exists());
    assert!(r.moa_toml().exists());
    assert_eq!(r.v1_dbs().len(), 2);
    let progress = r.progress();
    assert_eq!(progress["state"], "stopped", "{progress}");
    assert_eq!(progress["step"], n, "{progress}");
    assert_eq!(
        progress["imported"],
        json!(["default", "work"]),
        "{progress}"
    );
    let log = fs::read_to_string(r.tb.paths().log_dir().join("switch.log")).unwrap();
    assert!(
        log.contains(&format!(
            "the switch stopped at step {n}/9; moa switch back undoes it"
        )),
        "{log}"
    );
    // What switch back starts the spike's consoles with: on disk and on each pane.
    let listed = progress["consoles"].as_array().unwrap();
    assert_eq!(listed.len(), 2, "{progress}");
    for (b, before) in &consoles {
        let entry = listed.iter().find(|c| c["brain"] == *b).unwrap();
        assert_eq!(entry["pane"], before.id.as_str());
        let file = PathBuf::from(entry["file"].as_str().unwrap());
        let name = format!("console-{b}-{}.cmd", before.id.trim_start_matches('%'));
        assert_eq!(file.file_name().unwrap(), name.as_str(), "{progress}");
        assert_eq!(fs::read_to_string(&file).unwrap(), before.start);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        if r.panes(b).iter().any(|p| p.id == before.id) {
            let option = r.spike_tmux(
                b,
                &[
                    "show-options",
                    "-pqv",
                    "-t",
                    &before.id,
                    "@moa_switch_start",
                ],
            );
            assert_eq!(option, before.start, "{b}");
        }
    }

    // Stopped part-way, flag or not: switch back first.
    fs::remove_file(r.flag()).unwrap();
    let again = r.switch(&[]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        err(&again).contains(&format!(
            "the switch can't start: an earlier switch stopped at step {n}/9; run moa switch back first"
        )),
        "{}",
        err(&again)
    );
}

/// A progress file that can't be written before the flag stops the switch at that step
/// (here step 1, whose `switch/current` can't be written: a folder is in its place), and the
/// switch undoes itself: only the backups are left.
#[test]
fn an_unsaved_progress_before_the_flag_stops_the_switch() {
    let r = rig();
    r.spike_servers();
    let current = r.tb.paths().data_dir().join("switch/current");
    fs::create_dir_all(&current).unwrap();
    let consoles = [
        ("default", r.console("default")),
        ("work", r.console("work")),
    ];

    let o = r.switch(&[]);
    let stdout = out(&o);
    assert_eq!(o.status.code(), Some(1), "{stdout}{}", err(&o));
    assert!(
        stdout.contains("step 1/9 failed: the switch's progress couldn't be saved\n"),
        "{stdout}"
    );
    assert!(!stdout.contains("step 2/9"), "{stdout}");
    assert!(
        stdout.contains("undo of step 1/9: the backups stay in"),
        "{stdout}"
    );
    assert!(err(&o).contains("the switch was undone"), "{}", err(&o));
    assert!(!r.flag().exists());
    assert!(!r.moa_toml().exists());
    assert!(r.v1_dbs().is_empty());
    for (b, before) in &consoles {
        assert_eq!(&r.console(b), before, "{b}: the console was touched");
    }
}

/// A step-2 refusal says its backups may be removed. Once they are, a later switch still
/// starts: a home that was never switched is never sent to `moa switch back`.
#[test]
fn a_refused_switch_with_its_backups_removed_doesnt_block_the_next() {
    let r = rig_with_asks();
    settle_asks(&r.dbs()[1]);
    r.spike_servers();
    let o = r.switch(&[]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(out(&o).contains("you can remove them"), "{}", out(&o));
    let switch = r.tb.paths().data_dir().join("switch");
    for e in fs::read_dir(&switch).unwrap().flatten() {
        if e.path().is_dir() {
            fs::remove_dir_all(e.path()).unwrap();
        }
    }

    settle_asks(&r.dbs()[0]);
    let o = r.switch(&[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    assert_eq!(step_lines(&out(&o)).len(), 9, "{}", out(&o));
}

/// A switch whose own program is replaced while it runs (a rebuild, an upgrade) is the old
/// build until it ends: at step 6 moa's daemon runs the new one from that path, and the
/// switch stops there saying its program was replaced, never that another install runs
/// the brain. (It names its build from the start, not from when it first asks.)
#[test]
fn a_switch_replaced_while_it_runs_says_so_at_step_6() {
    let r = rig();
    r.spike_servers();
    // An install of the switch's own: it runs from there, and names it with --exe.
    let dir = r.root().join("inst");
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("moa");
    fs::copy(MOA, &exe).unwrap();
    std::os::unix::fs::symlink(&exe, dir.join("moactl")).unwrap();
    moa_testkit::first_run(&exe, &["build-id"]);
    let base = pause::fresh(r.root());
    let mut cmd = r.command_from(&exe, &[OsStr::new("--exe"), exe.as_os_str()]);
    cmd.env("MOA_TEST_OFFLINE_PAUSE", &base);
    let mut switch = Owned::spawn(&mut cmd);
    assert!(
        pause::wait_paused(&base, 1, &mut switch),
        "the switch never reached its import"
    );

    // A new build renamed over it, as a rebuild or an upgrade does.
    moa_testkit::rebuild_from(std::path::Path::new(MOA), &exe);
    // Both of its imports go on.
    pause::let_go(&base);
    pause::let_go(&base);

    let o = ended_within(switch, LOADED);
    let said = out(&o) + &err(&o);
    assert!(!o.status.success(), "{said}");
    assert!(said.contains("step 6/9 failed"), "{said}");
    assert!(
        said.contains("was replaced by a new build while it ran"),
        "{said}"
    );
    assert!(!said.contains("is run by"), "{said}");
}
