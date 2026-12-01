//! `first_run` runs a program the test just wrote, while other threads of the test start
//! programs, as `upgrade_e2e`'s status loops do during a rebuild. On Linux a child forked
//! while the copy was open for writing holds it open until the child's own exec, and the
//! kernel refuses to run the copy meanwhile ("Text file busy").

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use moa_testkit::{first_run, stub_acp};

/// How many copies are run: the race is Linux's; elsewhere a few show the copies run at
/// all (macOS assesses each new copy as it first runs, which takes a while).
const COPIES: usize = if cfg!(target_os = "linux") { 20 } else { 3 };

/// Sets the flag when dropped: the starting threads stop however the test ends.
struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn a_fresh_copy_runs_while_other_threads_start_programs() {
    let dir = tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .expect("a test folder");
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    // A start that failed would race nothing, and the test would pass empty.
                    let started = Command::new("true").status();
                    assert!(
                        started.as_ref().is_ok_and(|s| s.success()),
                        "`true` didn't run: {started:?}"
                    );
                }
            });
        }
        let _stop = StopOnDrop(&stop);
        for i in 0..COPIES {
            let copy = dir.path().join(i.to_string());
            std::fs::create_dir(&copy).expect("a folder for the copy");
            let exe = copy.join("stub-acp");
            std::fs::copy(stub_acp(), &exe).expect("a copy of stub-acp");
            first_run(&exe, &["build-id"]);
        }
    });
}
