//! The tests' side of the offline tools' test pause (`MOA_TEST_OFFLINE_PAUSE=<base>`; the
//! run's side is `pause_for_tests` in `src/adopt.rs`). Two files that only grow:
//!
//! - **`<base>.paused`:** each pause appends a line naming its own process (`<pid>`, one
//!   write), then reads the file back. Its number N is the place of that line, so no two
//!   pauses ever share one.
//! - **`<base>.released`:** the test appends a line to let a pause go; pause N goes once it
//!   has N lines.
//!
//! Every paused run gets a base of its own ([`fresh`]), so a run killed while paused never
//! shifts a later run's count.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Child;

use moa_testkit::wait_for;

use super::LOADED;

/// `path` with `end` after its name.
pub fn with_end(path: &Path, end: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(end);
    PathBuf::from(s)
}

pub fn paused_file(base: &Path) -> PathBuf {
    with_end(base, ".paused")
}

pub fn released_file(base: &Path) -> PathBuf {
    with_end(base, ".released")
}

/// The lines of `path`: none when it isn't there.
pub fn lines(path: &Path) -> usize {
    fs::read_to_string(path).map_or(0, |t| t.lines().count())
}

/// A base no run has used under `dir`: `pause-1`, `pause-2`, …
pub fn fresh(dir: &Path) -> PathBuf {
    (1..)
        .map(|i| dir.join(format!("pause-{i}")))
        .find(|b| !paused_file(b).exists() && !released_file(b).exists() && !b.exists())
        .unwrap()
}

/// Waits until `base` has seen `n` pauses, or `run` ended (`false`).
pub fn wait_paused(base: &Path, n: usize, run: &mut Child) -> bool {
    let there = wait_for(LOADED, || {
        if lines(&paused_file(base)) >= n {
            Some(true)
        } else {
            run.try_wait().unwrap().map(|_| false)
        }
    });
    there == Some(true)
}

/// Appends one release.
pub fn let_go(base: &Path) {
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(released_file(base))
        .unwrap();
    writeln!(f, "released").unwrap();
}

/// Lets the run's next pause go once it is there (a switch pauses in each brain's import,
/// with the flag set). `false` when the run ended first.
pub fn release(base: &Path, run: &mut Child) -> bool {
    let next = lines(&released_file(base)) + 1;
    if !wait_paused(base, next, run) {
        return false;
    }
    let_go(base);
    true
}
