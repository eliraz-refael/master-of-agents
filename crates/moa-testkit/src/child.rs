//! A child process a test owns: killed and reaped when dropped, and run to its end within a
//! limit. Tests only.

use std::ops::{Deref, DerefMut};
use std::process::{Child, Command, Output};
use std::time::Duration;

use crate::wait_for;

/// A child a test spawned, killed and waited for when it is dropped still running: a test
/// that panics or times out leaves no process behind.
pub struct Owned(Option<Child>);

impl Owned {
    pub fn spawn(cmd: &mut Command) -> Owned {
        Owned(Some(cmd.spawn().unwrap()))
    }

    /// The child, no longer owned: the caller waits for it.
    pub fn into_child(mut self) -> Child {
        self.0.take().unwrap()
    }
}

impl From<Child> for Owned {
    fn from(child: Child) -> Owned {
        Owned(Some(child))
    }
}

impl Deref for Owned {
    type Target = Child;
    fn deref(&self) -> &Child {
        self.0.as_ref().unwrap()
    }
}

impl DerefMut for Owned {
    fn deref_mut(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

/// `child` run to its end, or killed (and the test failed, with what it had printed) when it
/// hasn't ended within `limit`.
pub fn ended_within(child: impl Into<Owned>, limit: Duration) -> Output {
    let mut child = child.into();
    let done = wait_for(limit, || child.try_wait().unwrap());
    if done.is_none() {
        let _ = child.kill();
        let o = child.into_child().wait_with_output().unwrap();
        panic!(
            "still running after {limit:?}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    }
    child.into_child().wait_with_output().unwrap()
}
