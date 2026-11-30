//! The rehearsal rig (L15): the spike's own code, copied into a /tmp root and run there,
//! with fake agents, a stub ACP adapter and a guarded `PATH`.

#[path = "common/spike.rs"]
mod spike;
mod switch_rig;

use std::fs;
use std::process::{Command, Stdio};

use moa_testkit::{FakeStep, wait_for};
use serde_json::{Map, Value, json};
use spike::{SpikeRig, gained, master_chat};
use switch_rig::{LOADED, ended, repo_spike};

const ID: &str = "7c1d2e3f-4a5b-4c6d-8e7f-90a1b2c3d4e5";

fn start() -> FakeStep {
    FakeStep::Hook {
        event: "SessionStart".into(),
        fields: json!({"source": "startup"}).as_object().unwrap().clone(),
    }
}

/// The spike DB's row for `id`, once its hook has written one.
fn tracked(rig: &SpikeRig, brain: Option<&str>, id: &str) -> Map<String, Value> {
    wait_for(LOADED, || rig.spike_dump(brain).session(id).cloned())
        .unwrap_or_else(|| panic!("the spike never tracked {id}"))
}

/// The rig runs a copy of the spike under its root, so the repo's `spike/master-chat`
/// (where the default brain DB of a spike run in place would be) gains nothing after a spike
/// ran and tracked an agent.
#[test]
fn the_rig_never_runs_the_spike_in_place() {
    let before = master_chat(&repo_spike());
    let rig = SpikeRig::new();
    assert!(rig.spike.starts_with(rig.home()), "{}", rig.spike.display());
    assert_ne!(
        fs::canonicalize(&rig.spike).unwrap(),
        fs::canonicalize(repo_spike()).unwrap()
    );
    assert!(rig.spike.join("master-chat/hooks/track.sh").is_file());
    let term = rig.start_spike(None);
    rig.open_agent(None, "private/lantern", "acct-b", ID, &[start()]);
    tracked(&rig, None, ID);
    drop(term);
    assert_eq!(
        gained(&before, &repo_spike()),
        Vec::<std::path::PathBuf>::new()
    );
    rig.assert_contained();
}

/// The guard's `tmux` runs the real one only for a server under the root. A bare
/// `tmux -L moa` without the sandbox's `TMUX_TMPDIR` would reach the user's live spike
/// server: through the guard it exits 1 and is noted in `escape.log`. So is a `-S` socket
/// outside the root, or a `TMUX` naming one.
#[test]
fn the_rigs_tmux_refuses_other_servers() {
    let rig = SpikeRig::new();
    let guard_tmux = rig.guard().join("tmux");
    // Through `PATH`, as the spike calls it, and only once the guard is what `PATH` finds:
    // a rig whose guard isn't first never runs the command at all.
    let through_guard = |script: &str, unset: &[&str], set: &[(&str, &str)]| {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(format!(
                "[ \"$(command -v tmux)\" = '{}' ] || exit 99; {script}",
                guard_tmux.display()
            ))
            .env_clear()
            .envs(rig.env())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for k in unset {
            cmd.env_remove(k);
        }
        cmd.envs(set.iter().copied());
        ended(cmd.spawn().unwrap())
    };
    let log = rig.escape_log();

    let o = through_guard("tmux -L moa ls", &["TMUX_TMPDIR"], &[]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    let noted = fs::read_to_string(&log).expect("escape.log");
    assert_eq!(noted, "tmux -L moa ls\n");
    fs::remove_file(&log).unwrap();

    let elsewhere = format!("/tmp/moa-rig-elsewhere-{}/default", std::process::id());
    for (script, unset, set) in [
        // A socket path outside the root, whatever TMUX_TMPDIR says.
        (format!("tmux -u -S {elsewhere} ls"), &[][..], &[][..]),
        (format!("tmux -uS{elsewhere} ls"), &[][..], &[][..]),
        // A TMUX_TMPDIR outside the root, or one that climbs out of it.
        (
            "tmux -L moa ls".to_string(),
            &[][..],
            &[("TMUX_TMPDIR", "/tmp")][..],
        ),
        // No server named: tmux would take the one `TMUX` names.
        (
            "tmux ls".to_string(),
            &[][..],
            &[("TMUX", "/tmp/x,1,0")][..],
        ),
    ] {
        let o = through_guard(&script, unset, set);
        assert_eq!(o.status.code(), Some(1), "{script}: {o:?}");
        assert!(log.exists(), "{script} wasn't refused");
        fs::remove_file(&log).unwrap();
    }
    let climbs = format!("{}/../..", rig.tmux_tmpdir().display());
    let o = through_guard("tmux -L moa ls", &[], &[("TMUX_TMPDIR", &climbs)]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(log.exists(), "a TMUX_TMPDIR with .. wasn't refused");
    fs::remove_file(&log).unwrap();

    // The sandbox's own servers go through: by name in its folder, or by their path.
    let socket = rig
        .tmux_tmpdir()
        .join(format!("tmux-{}/moa", moa_platform::current_uid()));
    for (script, unset) in [
        (
            "tmux -L moa -f /dev/null new-session -d -s probe 'sleep 60'".to_string(),
            &[][..],
        ),
        ("tmux -L moa has-session -t probe".to_string(), &[][..]),
        (
            format!("tmux -S {} has-session -t probe", socket.display()),
            &["TMUX_TMPDIR"][..],
        ),
        ("tmux -L moa kill-server".to_string(), &[][..]),
    ] {
        let o = through_guard(&script, unset, &[]);
        assert!(o.status.success(), "{script}: {o:?}");
    }
    assert!(
        !log.exists(),
        "{}",
        fs::read_to_string(&log).unwrap_or_default()
    );
    rig.assert_contained();
}

/// The copied launcher starts the spike's cockpit in a terminal, and an agent opened
/// through the copied `moactl open --bg` is tracked in the copied spike DB by the copied
/// `track.sh`, which the account's `settings.json` hook runs: its session, on its pane.
#[test]
fn the_spike_tracks_a_fake_agent() {
    let rig = SpikeRig::new();
    let _term = rig.start_spike(None);
    let pane = rig.open_agent(
        None,
        "private/lantern",
        "acct-b",
        ID,
        &[start(), FakeStep::Hang],
    );
    assert!(pane.starts_with('%'), "{pane}");
    let row = tracked(&rig, None, ID);
    assert_eq!(row["pane"], json!(pane));
    assert_eq!(row["account"], json!("claude-acct-b"));
    assert_eq!(row["state"], json!("idle"));
    let cwd = rig.home().join("private/lantern");
    assert_eq!(row["cwd"], json!(cwd.to_str().unwrap()));
    let socket = row["tmux"].as_str().unwrap();
    assert!(socket.ends_with("/moa"), "{socket}");
    assert!(
        socket.contains(rig.home().file_name().unwrap().to_str().unwrap()),
        "{socket}"
    );
    let panes = rig.agent_panes();
    assert_eq!(
        panes.keys().collect::<Vec<_>>(),
        [&format!("default:{pane}")]
    );
    // The spike's start note came back as the agent's context: the hook ran whole. The row
    // is written partway through the hook, the context once it has exited.
    let note = wait_for(LOADED, || {
        fs::read_to_string(cwd.join(".fake-claude.context"))
            .ok()
            .filter(|c| c.contains("You're running inside moa"))
    });
    assert!(note.is_some(), "no start note in the agent's context");
    rig.assert_contained();
}
