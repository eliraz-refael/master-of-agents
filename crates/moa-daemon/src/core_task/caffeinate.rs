//! The core task's side of the keep-awake switch: the shared folder read into the core
//! (`Input::Caffeinate`) whenever a watch on it hears a change, every [`REREAD`], at start,
//! and right before the idle deadline acts; the switch's effects carried out.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use moa_core::caffeinate::Shared;
use moa_core::effect::CaffeinateFile;
use moa_platform::lock;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use super::Item;
use crate::caffeinate::{
    CaffeinateOptions, KeepAwake, REREAD, make_dir, read_shared, watched, write,
};
use crate::settled::Settled;

/// The switch, as one brain's core task holds it. The handle keeps a copy (the same
/// process), so a daemon handing over to its next image lets go even when its core is stuck.
#[derive(Clone)]
pub(crate) struct Caff {
    dir: PathBuf,
    brain: String,
    pid: u32,
    keep: Arc<Mutex<Box<dyn KeepAwake>>>,
    /// The keep-awake program failed to start: the next read says the machine can't be kept
    /// awake, so the core lets go, and the read after that holds again, which tries again.
    failed: Arc<AtomicBool>,
}

impl Caff {
    pub(crate) fn new(opts: CaffeinateOptions) -> Caff {
        Caff {
            dir: opts.dir,
            brain: opts.brain,
            pid: opts.pid,
            keep: Arc::new(Mutex::new(opts.keep_awake)),
            failed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The folder as it is now, and whether this machine can be kept awake: not, once, after
    /// the program failed to start.
    pub(crate) fn read(&self) -> Shared {
        let failed = self.failed.swap(false, Ordering::SeqCst);
        Shared {
            available: !failed && lock(&self.keep).available(),
            ..read_shared(&self.dir, &self.brain)
        }
    }

    /// `Effect::CaffeinateFile`. A file that can't be written is logged: the next read
    /// tells the core what is there.
    pub(crate) fn file(&self, file: CaffeinateFile, present: bool) {
        if let Err(e) = write(&self.dir, file, present, &self.brain, self.pid) {
            tracing::warn!(
                "the keep-awake switch's {file:?} file couldn't be {}: {}",
                if present { "written" } else { "removed" },
                e.kind()
            );
        }
    }

    /// `Effect::KeepAwake`. False when the program failed to start: the folder is to be read
    /// again at once ([`Caff::read`] then says the machine can't be kept awake), so the core
    /// doesn't believe it holds.
    #[must_use]
    pub(crate) fn keep_awake(&self, on: bool) -> bool {
        let mut keep = lock(&self.keep);
        if !on {
            keep.release();
        } else if let Err(e) = keep.hold() {
            tracing::warn!("the machine can't be kept awake: {}", e.kind());
            self.failed.store(true, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// The core has ended, or the daemon hands over to its next image: this brain holds
    /// nothing and works no more. Whatever comes next (the next image after an upgrade) reads
    /// the folder again and takes it up. Done twice, the second does nothing.
    pub(crate) fn end(&self) {
        lock(&self.keep).release();
        self.file(CaffeinateFile::Busy, false);
    }
}

/// Follows `dir`, asking the core to read it ([`Item::CaffeinateRead`]) once a change has
/// settled, and every [`REREAD`] whatever the watch hears, until the core has gone. The
/// folders are made first, so the watch has them to watch. Inside the runtime, and before
/// the first read, so a change after that read is heard.
pub(super) fn follow(dir: &Path, inbox: mpsc::WeakUnboundedSender<Item>) {
    if let Err(e) = make_dir(&dir.join("busy")) {
        tracing::warn!("the keep-awake switch's folder can't be made: {}", e.kind());
    }
    let at = dir.to_path_buf();
    let mut watch = Settled::new(
        "the keep-awake switch's folder",
        "it's read again every 30 s",
        move || watched(&at),
    );
    tokio::spawn(async move {
        let mut every = tokio::time::interval_at(tokio::time::Instant::now() + REREAD, REREAD);
        every.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = watch.next() => {}
                _ = every.tick() => {}
            }
            let Some(inbox) = inbox.upgrade() else { return };
            if inbox.send(Item::CaffeinateRead).is_err() {
                return;
            }
        }
    });
}
