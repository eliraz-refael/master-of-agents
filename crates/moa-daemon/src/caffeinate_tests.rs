//! Two brains' daemons sharing one switch through one folder.

use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use moa_core::caffeinate::{SAID_ON, UNAVAILABLE};
use moa_core::config::BrainName;
use moa_core::op::{Op, ReqId};
use moa_core::publish::Topic;
use moa_core::state::{CallerInfo, Deps};
use moa_testkit::brain::{TYPICAL_TZ, TypicalBrain};
use serde_json::{Value, json};

use super::*;
use crate::core_task::{CoreHandle, CoreOptions};
use crate::testing::{FakeKeepAwake, FakeTime};
use moa_platform::lock;

const PATIENCE: Duration = Duration::from_secs(10);

/// A brain's core over `brain`'s store, its busy file `busy/<name>` in the shared `dir`, and
/// `keep` as its keep-awake process.
async fn start(brain: &TypicalBrain, name: &str, dir: &Path, keep: &FakeKeepAwake) -> CoreHandle {
    let time = FakeTime::new(brain.now().wall);
    start_at(brain, brain.db.clone(), name, dir, keep, &time).await
}

/// [`start`], with the store at `db` and on `time`.
async fn start_at(
    brain: &TypicalBrain,
    db: PathBuf,
    name: &str,
    dir: &Path,
    keep: &FakeKeepAwake,
    time: &Arc<FakeTime>,
) -> CoreHandle {
    let opts = CoreOptions {
        brain: BrainName::default_brain(),
        config: brain.config(),
        deps: Deps::default(),
        tz: TimeZone::posix(TYPICAL_TZ).unwrap(),
        clock: time.clone(),
        alarm: Box::new(time.alarm()),
        db,
        backups: brain.dir.path().join("backups"),
        events_capacity: 16,
        tmux: None,
        spool: None,
        facts: None,
        caffeinate: Some(CaffeinateOptions {
            dir: dir.to_path_buf(),
            brain: name.to_string(),
            pid: std::process::id(),
            keep_awake: Box::new(keep.clone()),
        }),
    };
    tokio::time::timeout(PATIENCE, CoreHandle::start(opts))
        .await
        .expect("the core starts in time")
        .expect("the core starts")
}

/// Waits until `core`'s switch, as its status topic shows it, is `on` and `asking`.
async fn shows(core: &CoreHandle, on: bool, asking: bool) {
    shows_here(core, on, asking, true).await;
}

/// [`shows`], and `available`.
async fn shows_here(core: &CoreHandle, on: bool, asking: bool, available: bool) {
    let want = json!({"key": "caffeinate", "on": on, "asking": asking, "available": available});
    let mut model = core.model();
    let seen = tokio::time::timeout(PATIENCE, async {
        loop {
            let row = model
                .borrow_and_update()
                .topics
                .get(&Topic::Status)
                .and_then(|rows| rows.get("caffeinate").cloned())
                .unwrap_or(Value::Null);
            if row == want {
                return;
            }
            if model.changed().await.is_err() {
                panic!("the core stopped; its switch showed {row}");
            }
        }
    })
    .await;
    assert!(seen.is_ok(), "the switch never showed {want}");
}

/// Focus 2: two brains busy at once in `ask` both ask; one answer, on either brain, clears
/// the question on both, and both hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_brains_share_one_answer() {
    let root = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path().join("state/caffeinate");
    // A third brain is at work: its busy file names a live process (this test's).
    write(
        &dir,
        CaffeinateFile::Busy,
        true,
        "third",
        std::process::id(),
    )
    .unwrap();
    let (brain_a, brain_b) = (TypicalBrain::new(), TypicalBrain::new());
    let (keep_a, keep_b) = (FakeKeepAwake::new(true), FakeKeepAwake::new(true));
    let a = start(&brain_a, "a", &dir, &keep_a).await;
    let b = start(&brain_b, "b", &dir, &keep_b).await;

    // Each read the folder at its start: work is under way, so both ask.
    shows(&a, false, true).await;
    shows(&b, false, true).await;
    assert!(!keep_a.holding() && !keep_b.holding());

    // `moactl caffeinate on`, on brain B.
    let (conn, mut replies) = b.open_conn();
    let on = Op::Caffeinate {
        to: Some("on".into()),
    };
    b.send(conn, ReqId(1), CallerInfo::default(), on);
    let (_, reply) = tokio::time::timeout(PATIENCE, replies.recv())
        .await
        .expect("B answers in time")
        .expect("an answer");
    assert_eq!(reply.expect("B turns it on").text, SAID_ON);
    assert!(dir.join("on").exists());
    shows(&b, true, false).await;
    assert!(keep_b.holding());

    // A's next read clears its question, and it holds too.
    shows(&a, true, false).await;
    assert!(keep_a.holding());

    // Each lets go as it stops, and takes its busy file with it.
    for core in [&a, &b] {
        tokio::time::timeout(PATIENCE, core.stop())
            .await
            .expect("the core stops");
        tokio::time::timeout(PATIENCE, core.ended())
            .await
            .expect("the core ends");
    }
    assert!(!keep_a.holding() && !keep_b.holding());
    assert!(!dir.join("busy/a").exists() && !dir.join("busy/b").exists());
    // The switch itself stays on, for the brains still at work.
    assert!(dir.join("on").exists() && dir.join("busy/third").exists());
}

/// Focus 1, through the daemon: a leftover `on` and the busy file of a brain whose daemon
/// died. The dead brain counts as idle, so the switch turns off once `idle_minutes` have
/// gone, and the folder is read again right before the deadline acts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_brains_busy_file_lets_the_switch_turn_off() {
    let root = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path().join("state/caffeinate");
    let dead = {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    };
    write(&dir, CaffeinateFile::Busy, true, "gone", dead).unwrap();
    write(&dir, CaffeinateFile::On, true, "gone", dead).unwrap();
    let brain = TypicalBrain::new();
    let keep = FakeKeepAwake::new(true);
    let time = FakeTime::new(brain.now().wall);
    // A brain with no sessions: nothing of its own works.
    let empty = brain.dir.path().join("empty.db");
    let a = start_at(&brain, empty, "a", &dir, &keep, &time).await;
    shows(&a, true, false).await;
    assert!(keep.holding());
    // The countdown was armed by the read at start.
    let idle = brain.config().caffeinate.idle_ms;
    time.advance(Duration::from_millis(u64::try_from(idle).unwrap()));
    shows(&a, false, false).await;
    assert!(!keep.holding());
    assert!(!dir.join("on").exists());
    let stepped = lock(&a.stats().stepped).clone();
    let fired = stepped
        .iter()
        .rposition(|k| *k == "Timer")
        .expect("the deadline fired");
    assert_eq!(stepped[fired - 1], "Caffeinate", "{stepped:?}");
    tokio::time::timeout(PATIENCE, a.stop())
        .await
        .expect("the core stops");
}

/// Focus 4, through the daemon: with no keep-awake program, `caffeinate on` is refused and
/// writes no `on`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn on_is_refused_where_nothing_keeps_the_machine_awake() {
    let root = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path().join("state/caffeinate");
    let brain = TypicalBrain::new();
    let keep = FakeKeepAwake::new(false);
    let a = start(&brain, "a", &dir, &keep).await;
    let (conn, mut replies) = a.open_conn();
    let on = Op::Caffeinate {
        to: Some("on".into()),
    };
    a.send(conn, ReqId(1), CallerInfo::default(), on);
    let (_, reply) = tokio::time::timeout(PATIENCE, replies.recv())
        .await
        .expect("an answer in time")
        .expect("an answer");
    assert_eq!(reply.expect_err("refused").0, UNAVAILABLE);
    assert!(!dir.join("on").exists());
    assert!(keep.said().is_empty(), "{:?}", keep.said());
    tokio::time::timeout(PATIENCE, a.stop())
        .await
        .expect("the core stops");
}

/// Minor 1 of the review: at an upgrade the handle lets go of the switch whatever the core
/// got to, so no keep-awake process outlives the handover (the next image keeps the pid)
/// and no busy file of this brain is left naming a pid that stays alive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upgrade_lets_go_of_the_switch() {
    let root = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path().join("state/caffeinate");
    let brain = TypicalBrain::new();
    let keep = FakeKeepAwake::new(true);
    let a = start(&brain, "a", &dir, &keep).await;
    // The fixture's sessions work: the brain has its busy file.
    assert!(dir.join("busy/a").exists());
    let (conn, mut replies) = a.open_conn();
    let on = Op::Caffeinate {
        to: Some("on".into()),
    };
    a.send(conn, ReqId(1), CallerInfo::default(), on);
    let (_, reply) = tokio::time::timeout(PATIENCE, replies.recv())
        .await
        .expect("an answer in time")
        .expect("an answer");
    assert!(reply.is_ok(), "{reply:?}");
    assert!(keep.holding());

    a.let_go_of_the_switch();
    assert!(!keep.holding());
    assert!(!dir.join("busy/a").exists());
    tokio::time::timeout(PATIENCE, a.stop())
        .await
        .expect("the core stops");
}

/// The keep-awake program fails to start: the core hears the machine can't be kept awake
/// (a read with `available` false). A later read, with the program working again, holds
/// again, which starts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_start_is_tried_again() {
    let root = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap();
    let dir = root.path().join("state/caffeinate");
    let brain = TypicalBrain::new();
    let keep = FakeKeepAwake::new(true);
    let a = start(&brain, "a", &dir, &keep).await;
    // The fixture's sessions work: it asks.
    shows(&a, false, true).await;
    keep.set_hold_fails(true);
    let (conn, mut replies) = a.open_conn();
    let on = Op::Caffeinate {
        to: Some("on".into()),
    };
    a.send(conn, ReqId(1), CallerInfo::default(), on);
    let (_, reply) = tokio::time::timeout(PATIENCE, replies.recv())
        .await
        .expect("an answer in time")
        .expect("an answer");
    assert_eq!(reply.expect("on").text, SAID_ON);
    // The start failed: the core is told the machine can't be kept awake here.
    shows_here(&a, true, false, false).await;
    assert!(!keep.holding());
    // The program starts again: the next read holds again, and it runs.
    keep.set_hold_fails(false);
    a.read_the_switch();
    shows_here(&a, true, false, true).await;
    let held = tokio::time::timeout(PATIENCE, async {
        while !keep.holding() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(held.is_ok(), "{:?}", keep.said());
    tokio::time::timeout(PATIENCE, a.stop())
        .await
        .expect("the core stops");
}
