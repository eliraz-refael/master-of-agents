//! The switch rehearsal (roadmap 10.8, §11.8): the spike's real code, copied into a /tmp root
//! and run there with fake agents (fake-claude) and a stub ACP adapter, is switched to v1 and
//! back, three times over, on the real clock. Every agent keeps its pane and its process,
//! every turn lands where the flag says, and nothing reaches outside the root.
//!
//! Each wait waits on something it can see: a row in a spike DB or v1's brain, a pane's tags,
//! a command's exit. An agent's turns go when the test opens their gates.

#[path = "common/spike.rs"]
mod spike;
mod switch_rig;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use moa_testkit::brain::TYPICAL_TZ;
use moa_testkit::{FakeStep, ids, wait_for};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{Map, Value, json};
use spike::{SpikeRig, gate_step};
use switch_rig::{LOADED, SPIKE_ENV, err, out, step_lines};

/// The rehearsal's agents' conversations.
const LANTERN: &str = "7c1d2e3f-4a5b-4c6d-8e7f-90a1b2c3d4e5";
const LAMP: &str = "8d2e3f4a-5b6c-4d7e-9f80-a1b2c3d4e5f6";
const FORGE: &str = "9e3f4a5b-6c7d-4e8f-a091-b2c3d4e5f6a7";

/// How many times the rehearsal switches over and back.
const ROUNDS: usize = 3;

/// One agent the spike opened: on brain `brain`'s server (`None`: the default brain's), in
/// `~/<folder>`, on account `account`.
struct Agent {
    brain: Option<&'static str>,
    folder: &'static str,
    account: &'static str,
    id: &'static str,
}

impl Agent {
    fn brain(&self) -> &'static str {
        self.brain.unwrap_or("default")
    }
}

/// Two agents on the default brain (`acct-b` tracks only `~/private`), and one on `work`
/// through `acct-a`'s routing (it sends its sessions there, except under `~/private`).
const AGENTS: [Agent; 3] = [
    Agent {
        brain: None,
        folder: "private/lantern",
        account: "acct-b",
        id: LANTERN,
    },
    Agent {
        brain: None,
        folder: "private/lamp",
        account: "acct-b",
        id: LAMP,
    },
    Agent {
        brain: Some("work"),
        folder: "work/forge",
        account: "acct-a",
        id: FORGE,
    },
];

fn hook(event: &str, fields: Value) -> FakeStep {
    FakeStep::Hook {
        event: event.into(),
        fields: fields.as_object().unwrap().clone(),
    }
}

fn start() -> FakeStep {
    hook("SessionStart", json!({"source": "startup"}))
}

/// A turn: the prompt `prompt`, then its end.
fn turn(prompt: &str) -> [FakeStep; 2] {
    [
        hook("UserPromptSubmit", json!({"prompt": prompt})),
        hook("Stop", json!({"last_assistant_message": "done"})),
    ]
}

/// The prompt of the spike's turn in round `round` (0: before the first switch).
fn spike_prompt(round: usize) -> String {
    format!("spike turn {round}")
}

/// The prompt of v1's turn in round `round`.
fn v1_prompt(round: usize) -> String {
    format!("v1 turn {round}")
}

/// A rehearsal agent's script: it starts and takes the spike's first turn, then in each
/// round a turn under v1 (gate `2r - 1`) and one under the spike again (gate `2r`).
fn rehearsal_script() -> Vec<FakeStep> {
    let mut steps = vec![start()];
    steps.extend(turn(&spike_prompt(0)));
    for round in 1..=ROUNDS {
        steps.push(gate_step(2 * round - 1));
        steps.extend(turn(&v1_prompt(round)));
        steps.push(gate_step(2 * round));
        steps.extend(turn(&spike_prompt(round)));
    }
    steps.push(FakeStep::Hang);
    steps
}

/// Today, where the fixtures (and the switch's `--tz`) are.
fn today() -> String {
    let tz = jiff::tz::TimeZone::posix(TYPICAL_TZ).unwrap();
    jiff::Timestamp::now().to_zoned(tz).date().to_string()
}

/// Brain `brain`'s spike `sessions` row of conversation `id`, once `want` holds for it.
#[track_caller]
fn spike_row(
    rig: &SpikeRig,
    brain: Option<&str>,
    id: &str,
    want: impl Fn(&Map<String, Value>) -> bool,
) -> Map<String, Value> {
    let found = wait_for(LOADED, || {
        rig.spike_dump(brain)
            .session(id)
            .filter(|r| want(r))
            .cloned()
    });
    found.unwrap_or_else(|| {
        panic!(
            "the {} spike's row of {id} never came: {:?}",
            brain.unwrap_or("default"),
            rig.spike_dump(brain).session(id)
        )
    })
}

/// A turn the spike tracked: the row's last prompt is `prompt`, and it's idle again.
fn spike_turn(prompt: &str) -> impl Fn(&Map<String, Value>) -> bool + '_ {
    move |r| r["last_prompt"] == json!(prompt) && r["state"] == json!("idle")
}

/// v1's session of conversation `conv` in brain `brain`: its id, last prompt and the end of
/// its last turn. Read-only, from the brain's DB.
#[derive(Debug, Clone, PartialEq)]
struct V1Session {
    id: String,
    last_prompt: Option<String>,
    last_turn_end_at: Option<i64>,
    /// `pane_bindings`: its pane and that pane's process.
    pane: Option<(String, i64)>,
}

fn v1_session(rig: &SpikeRig, brain: &str, conv: &str) -> Option<V1Session> {
    let db = rig.paths().db(brain);
    let c = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    c.busy_timeout(std::time::Duration::from_secs(5)).ok()?;
    c.query_row(
        "SELECT s.id, s.last_prompt, s.last_turn_end_at, b.pane_id, b.pane_pid \
         FROM conversations c JOIN sessions s ON s.id = c.session_id \
         LEFT JOIN pane_bindings b ON b.session_id = s.id WHERE c.conversation_id = ?1",
        [conv],
        |r| {
            let pane: Option<String> = r.get(3)?;
            let pid: Option<i64> = r.get(4)?;
            Ok(V1Session {
                id: r.get(0)?,
                last_prompt: r.get(1)?,
                last_turn_end_at: r.get(2)?,
                pane: pane.zip(pid),
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

/// `moactl ls --json` of v1's brain `brain`.
fn v1_ls(rig: &SpikeRig, brain: &str) -> Vec<Value> {
    let o = rig.v1_ctl(brain, &["--json", "ls"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    serde_json::from_str::<Value>(&out(&o))
        .unwrap()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The spike's own `moactl ls --json` in brain `brain`.
fn spike_ls(rig: &SpikeRig, brain: Option<&str>) -> Vec<Value> {
    let o = rig.spike_ctl(brain, &["ls", "--json"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    serde_json::from_str::<Value>(&out(&o))
        .unwrap()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// One pane of a brain's server, as the rehearsal looks at it.
#[derive(Debug, Clone)]
struct Seen {
    pane: String,
    pid: u32,
    session: String,
    window: String,
    window_panes: usize,
    panel: String,
    view: String,
}

fn panes(rig: &SpikeRig, brain: &str) -> Vec<Seen> {
    let f = "#{pane_id}\t#{pane_pid}\t#{session_name}\t#{window_name}\t#{window_panes}\t#{@moa_panel}\t#{@moa_view}";
    let Ok(text) = rig.spike_tmux(brain, &["list-panes", "-a", "-F", f]) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(7, '\t').collect();
            (f.len() == 7).then(|| Seen {
                pane: f[0].into(),
                pid: f[1].parse().unwrap(),
                session: f[2].into(),
                window: f[3].into(),
                window_panes: f[4].parse().unwrap(),
                panel: f[5].into(),
                view: f[6].into(),
            })
        })
        .collect()
}

/// The sid of brain `brain`'s spike `meta.console_thread`.
fn console_sid(rig: &SpikeRig, brain: Option<&str>) -> Option<String> {
    let dump = rig.spike_dump(brain);
    let row = dump
        .rows("meta")
        .iter()
        .find(|r| r["key"] == json!("console_thread"))?;
    let value: Value = serde_json::from_str(row["value"].as_str()?).ok()?;
    Some(value["sid"].as_str()?.to_string())
}

/// Sets brain `brain`'s spike `meta.console_thread` to a thread of today (in the fixtures'
/// zone, as the switch reads it) on `account`'s store, as the spike's console keeps it. It
/// waits first for the console's own start to write its new thread (the fixtures' thread,
/// `S1_WORKING`'s, is an old day's), so nothing writes over this one.
fn console_thread_today(rig: &SpikeRig, brain: Option<&str>, account: &str) {
    let started = wait_for(LOADED, || {
        console_sid(rig, brain).filter(|sid| sid != ids::S1_WORKING)
    });
    assert!(
        started.is_some(),
        "the {} spike's console never started its thread",
        brain.unwrap_or("default")
    );
    let value = json!({
        "sid": "0193aaaa-bbbb-4000-8000-00000000c0de",
        "date": today(),
        "account": rig.store(account),
    })
    .to_string();
    let c = Connection::open(rig.spike_db(brain)).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
    c.execute(
        "INSERT INTO meta(key, value) VALUES('console_thread', ?1) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [&value],
    )
    .unwrap();
}

/// The spike's two brains running: their spikes started, the rehearsal's agents opened (the
/// lamp put in the default cockpit's spot) and their first turn tracked, and each brain's
/// console thread today's. Returns each agent's pane.
fn the_spike_runs(rig: &SpikeRig) -> BTreeMap<&'static str, String> {
    let mut panes_of = BTreeMap::new();
    for a in &AGENTS {
        let pane = rig.open_agent(a.brain, a.folder, a.account, a.id, &rehearsal_script());
        panes_of.insert(a.id, pane);
    }
    for a in &AGENTS {
        let row = spike_row(rig, a.brain, a.id, spike_turn(&spike_prompt(0)));
        assert_eq!(row["pane"], json!(panes_of[a.id]), "{}", a.id);
    }
    // The lamp in the cockpit's spot, by the spike's own commands: a layout with a spot,
    // then `focus`.
    let o = rig.spike_ctl(None, &["layout", "apply", "focus"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let slot = wait_for(LOADED, || {
        panes(rig, "default")
            .into_iter()
            .find(|p| p.panel == "agent-slot" && p.window == "moa")
    });
    assert!(slot.is_some(), "no spot: {:?}", panes(rig, "default"));
    let o = rig.spike_ctl(None, &["focus", LAMP]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let lamp = panes_of[LAMP].clone();
    let spotted = wait_for(LOADED, || {
        panes(rig, "default")
            .into_iter()
            .find(|p| p.pane == lamp && p.panel == "agent" && p.window == "moa")
    });
    assert!(
        spotted.is_some(),
        "the lamp never came to the spot: {:?}",
        panes(rig, "default")
    );
    console_thread_today(rig, None, "acct-b");
    console_thread_today(rig, Some("work"), "acct-a");
    panes_of
}

/// The checks after a switch (step 3 of the rehearsal).
fn assert_switched(
    rig: &SpikeRig,
    o: &std::process::Output,
    before: &BTreeMap<String, u32>,
    panes_of: &BTreeMap<&str, String>,
) {
    let stdout = out(o);
    assert!(o.status.success(), "{stdout}{}", err(o));
    assert_eq!(step_lines(&stdout).len(), 9, "{stdout}");
    // Every agent kept its pane and its process.
    assert_eq!(&rig.agent_panes(), before, "{stdout}");
    // Each conversation is a session of its brain's, bound to its pane.
    for a in &AGENTS {
        let rows = v1_ls(rig, a.brain());
        let row = rows
            .iter()
            .find(|r| r["conversation"] == json!(a.id))
            .unwrap_or_else(|| panic!("{} isn't in v1's ls: {rows:?}", a.id));
        assert!(row.get("untracked").is_none(), "{row}");
        let s = v1_session(rig, a.brain(), a.id).unwrap();
        assert_eq!(row["id"], json!(s.id), "{row}");
        let (pane, pid) = s.pane.clone().unwrap_or_default();
        assert_eq!(pane, panes_of[a.id], "{}: {s:?}", a.id);
        assert_eq!(
            Some(&u32::try_from(pid).unwrap()),
            before.get(&format!("{}:{pane}", a.brain())),
            "{}: {s:?}",
            a.id
        );
    }
    for b in ["default", "work"] {
        let now = panes(rig, b);
        // No spike panel is left; moa's panels are up.
        let spike_panels: Vec<&Seen> = now
            .iter()
            .filter(|p| !p.panel.is_empty() && p.panel != "agent")
            .collect();
        assert!(spike_panels.is_empty(), "{b}: {spike_panels:?}");
        assert!(
            now.iter()
                .any(|p| !p.view.is_empty() && p.view != "agent" && p.session == "moa"),
            "{b}: no panel of moa's in {now:?}"
        );
    }
    // The flag names the install copy.
    let flag = fs::read_to_string(rig.paths().live_flag()).unwrap();
    assert_eq!(flag.lines().next(), rig.exe.to_str(), "{flag}");
    // Today's thread goes on, in both brains.
    for b in ["default", "work"] {
        let line = format!("the {b} brain: today's thread goes on at moa's next turn");
        assert!(stdout.contains(&line), "no {line:?} in:\n{stdout}");
    }
}

/// A turn of each agent's under v1 (gate `2 * round - 1`): its v1 session's last turn ends
/// later than before, with this round's prompt.
fn a_turn_under_v1(rig: &SpikeRig, round: usize) {
    for a in &AGENTS {
        let was = v1_session(rig, a.brain(), a.id)
            .and_then(|s| s.last_turn_end_at)
            .unwrap_or(0);
        assert_eq!(rig.gate(a.folder), 2 * round - 1);
        let prompt = v1_prompt(round);
        let moved = wait_for(LOADED, || {
            v1_session(rig, a.brain(), a.id).filter(|s| {
                s.last_prompt.as_deref() == Some(prompt.as_str())
                    && s.last_turn_end_at.is_some_and(|t| t > was)
            })
        });
        assert!(
            moved.is_some(),
            "{}'s turn under v1 never landed: {:?}",
            a.id,
            v1_session(rig, a.brain(), a.id)
        );
    }
}

/// The checks after a switch back (step 5 of the rehearsal), then a turn of each agent's
/// under the spike (gate `2 * round`), which its spike `sessions` row shows.
fn assert_back(
    rig: &SpikeRig,
    o: &std::process::Output,
    before: &BTreeMap<String, u32>,
    round: usize,
) {
    let stdout = out(o);
    assert!(o.status.success(), "{stdout}{}", err(o));
    assert!(
        stdout.contains("the spike is back: run moa (and moa work) in a new terminal tab"),
        "{stdout}"
    );
    assert!(!rig.paths().live_flag().exists());
    assert_eq!(&rig.agent_panes(), before, "{stdout}");
    // The spike's cockpit is built again: its console, in a window named `moa`.
    for b in ["default", "work"] {
        let now = panes(rig, b);
        assert!(
            now.iter()
                .any(|p| p.panel == "console" && p.window == "moa" && p.session == "moa"),
            "{b}: no spike cockpit in {now:?}\n{stdout}"
        );
        assert!(
            now.iter().all(|p| p.view.is_empty() || p.view == "agent"),
            "{b}: a panel of moa's is left in {now:?}"
        );
    }
    let prompt = spike_prompt(round);
    for a in &AGENTS {
        assert_eq!(rig.gate(a.folder), 2 * round);
        spike_row(rig, a.brain, a.id, spike_turn(&prompt));
    }
}

/// The spike launcher's environment ([`SPIKE_ENV`]) that brain `b`'s server holds, as
/// `NAME=value` lines.
fn spike_env(rig: &SpikeRig, b: &str) -> Vec<String> {
    let env = rig.spike_tmux(b, &["show-environment", "-g"]).unwrap();
    env.lines()
        .filter(|l| SPIKE_ENV.iter().any(|n| l.starts_with(&format!("{n}="))))
        .map(str::to_string)
        .collect()
}

/// Roadmap 10.8: the spike runs; the dry run says the export matches; then three times over,
/// the switch, a turn under v1, the way back and a turn under the spike, with every agent
/// kept, every turn where the flag says, and the frozen spike DBs untouched while v1 runs.
#[test]
fn the_switch_rehearsal_passes_three_times() {
    let rig = SpikeRig::new();
    let _default = rig.start_spike(None);
    let _work = rig.start_spike(Some("work"));
    let panes_of = the_spike_runs(&rig);
    let before = rig.agent_panes();
    assert_eq!(before.len(), AGENTS.len(), "{before:?}");
    // What the spike's launcher left in its servers' environment (`brain.sh`'s at least).
    let env_before = ["default", "work"].map(|b| spike_env(&rig, b));
    for env in &env_before {
        assert!(env.iter().any(|l| l.starts_with("MOA_DB=")), "{env:?}");
    }

    // The dry run.
    let o = rig.switch(&["--dry-run"]);
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    assert_eq!(stdout.matches("the export matches").count(), 2, "{stdout}");
    assert!(!rig.paths().live_flag().exists());

    for round in 1..=ROUNDS {
        let o = rig.switch(&[]);
        assert_switched(&rig, &o, &before, &panes_of);
        // The spike's environment is off its servers: no new tab inherits it.
        for b in ["default", "work"] {
            assert_eq!(
                spike_env(&rig, b),
                Vec::<String>::new(),
                "round {round}: {b}"
            );
        }
        // Once switched, nothing of the spike's writes its DBs (its consoles are stopped and
        // its hooks forward to v1), and v1 never does: the frozen DBs stay as they are now.
        let dumps = [rig.spike_dump(None), rig.spike_dump(Some("work"))];
        a_turn_under_v1(&rig, round);
        assert_eq!(
            [rig.spike_dump(None), rig.spike_dump(Some("work"))],
            dumps,
            "round {round}: a spike DB changed while v1 ran"
        );
        let o = rig.switch_back();
        assert_back(&rig, &o, &before, round);
        // And back on them, as the spike's launcher left it.
        let env = ["default", "work"].map(|b| spike_env(&rig, b));
        assert_eq!(env, env_before, "round {round}");
        // The respawned consoles start their threads before the next round's switch.
        rig.console_settled("default");
        rig.console_settled("work");
    }
    rig.assert_contained();
}

/// Review Focus 2: a session v1 launched sits in the cockpit's spot when the switch goes
/// back. It's moved to a tab of its own, with the same pane and process; only moa's panels
/// are closed.
#[test]
fn switch_back_never_kills_the_spot_agent() {
    let rig = SpikeRig::new();
    let _default = rig.start_spike(None);
    let _work = rig.start_spike(Some("work"));
    let o = rig.switch(&[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));

    // A session v1 opens, then shows in its cockpit's spot.
    let dir = rig.home().join("private/beacon");
    fs::create_dir_all(&dir).unwrap();
    moa_testkit::write_script(&dir, &[start(), FakeStep::Hang]);
    let o = rig.v1_ctl(
        "default",
        &[
            "--json",
            "open",
            dir.to_str().unwrap(),
            "--account",
            "claude-acct-b",
            "--bg",
        ],
    );
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let opened: Value = serde_json::from_str(&out(&o)).unwrap();
    let id = opened["id"].as_str().unwrap_or_else(|| panic!("{opened}"));
    // A cockpit with a spot (the spike's `focus` layout, which moa reads too), then the
    // session shown in it.
    let o = rig.v1_ctl("default", &["layout", "apply", "focus"]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let o = rig.v1_ctl("default", &["focus", id]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let spot = wait_for(LOADED, || {
        panes(&rig, "default")
            .into_iter()
            .find(|p| p.view == "agent" && p.window == "moa" && p.session == "moa")
    })
    .unwrap_or_else(|| panic!("no agent in the spot: {:?}", panes(&rig, "default")));

    let o = rig.switch_back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    let now = panes(&rig, "default");
    let kept = now
        .iter()
        .find(|p| p.pane == spot.pane)
        .unwrap_or_else(|| panic!("the spot's agent {spot:?} is gone: {now:?}"));
    assert_eq!(kept.pid, spot.pid, "{kept:?}");
    assert_eq!(kept.session, "moa", "{kept:?}");
    assert_ne!(kept.window, "moa", "{kept:?}");
    assert_eq!(kept.window_panes, 1, "not in a tab of its own: {kept:?}");
    // Only moa's panels died, and none of them is left.
    assert!(
        now.iter().all(|p| p.view.is_empty() || p.view == "agent"),
        "a panel of moa's is left in {now:?}"
    );
    rig.assert_contained();
}

/// Review Focus 5: a spike agent `/clear`s while v1 runs. Its new conversation is v1's, and
/// once switched back, the spike's row for that pane holds it, alive, so the spike never
/// resumes a second agent for it.
#[test]
fn a_clear_under_v1_exports_the_new_conversation() {
    let rig = SpikeRig::new();
    let _default = rig.start_spike(None);
    let _work = rig.start_spike(Some("work"));
    let pane = rig.open_agent(
        None,
        "private/lantern",
        "acct-b",
        LANTERN,
        &[start(), gate_step(1), FakeStep::Clear, FakeStep::Hang],
    );
    spike_row(&rig, None, LANTERN, |r| r["state"] == json!("idle"));
    let o = rig.switch(&[]);
    assert!(o.status.success(), "{}{}", out(&o), err(&o));

    // The id fake-claude's `/clear` takes after LANTERN's.
    let cleared = "7c1d2e3f-4a5b-4c6d-8e7f-90a1b2c3d4e6";
    let was = v1_session(&rig, "default", LANTERN).expect("the lantern in v1");
    assert_eq!(rig.gate("private/lantern"), 1);
    let now = wait_for(LOADED, || {
        v1_session(&rig, "default", cleared).filter(|s| s.pane.is_some())
    })
    .unwrap_or_else(|| {
        panic!(
            "v1 never saw the new conversation: {:?}",
            v1_ls(&rig, "default")
        )
    });
    assert_eq!(now.id, was.id, "a /clear goes on in the same session");

    let o = rig.switch_back();
    assert!(o.status.success(), "{}{}", out(&o), err(&o));
    // The rows on this pane of this server (a fixture's row names the same pane id on another).
    let rows = rig.spike_dump(None);
    let here = |r: &&Map<String, Value>| {
        r["tmux"]
            .as_str()
            .is_some_and(|t| Path::new(t).starts_with(rig.home()))
    };
    let on_pane: Vec<&Map<String, Value>> = rows
        .rows("sessions")
        .iter()
        .filter(|r| r["pane"] == json!(pane))
        .filter(here)
        .collect();
    assert_eq!(on_pane.len(), 1, "{on_pane:?}");
    assert_eq!(on_pane[0]["session_id"], json!(cleared), "{on_pane:?}");
    let ls = spike_ls(&rig, None);
    let row = ls
        .iter()
        .find(|r| r["id"] == json!(cleared))
        .unwrap_or_else(|| panic!("the spike doesn't list {cleared}: {ls:?}"));
    assert_eq!(row["alive"], json!("live"), "{row}");
    assert!(
        !ls.iter().any(|r| r["untracked"] == json!(pane)),
        "the spike sees {pane} as untracked: {ls:?}"
    );
    rig.assert_contained();
}
