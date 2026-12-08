//! The conversation scans the core asks for ([`Effect::ScanConversations`]), run off its task
//! on a blocking thread, one at a time. A scan asked for while one runs waits, the newest
//! such ask only, and runs once the running scan's result has been handed on: two results
//! never race, so an older scan can't replace a newer one in the core's index.
//!
//! [`Effect::ScanConversations`]: moa_core::effect::Effect::ScanConversations

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use moa_agents::claude::index::Scanner;
use moa_core::model::FoundConversation;
use moa_platform::lock;

type ScanFn = dyn Fn(&[PathBuf]) -> Vec<FoundConversation> + Send + Sync;

/// The daemon's scans of the conversation stores. Clones share the scanner and the queue.
#[derive(Clone)]
pub(super) struct Scans {
    scan: Arc<ScanFn>,
    queue: Arc<Mutex<Queue>>,
}

#[derive(Default)]
struct Queue {
    running: bool,
    /// The stores of the newest scan asked for while one ran: it runs after that one.
    again: Option<Vec<PathBuf>>,
}

impl Scans {
    /// Scans of Claude's stores, through one [`Scanner`], which reads a transcript again only
    /// when it changed.
    pub(super) fn claude() -> Scans {
        let scanner = Arc::new(Mutex::new(Scanner::default()));
        Scans::with(move |stores| lock(&scanner).scan(stores))
    }

    /// Scans that run `scan`.
    pub(super) fn with(
        scan: impl Fn(&[PathBuf]) -> Vec<FoundConversation> + Send + Sync + 'static,
    ) -> Scans {
        Scans {
            scan: Arc::new(scan),
            queue: Arc::default(),
        }
    }

    /// Scans `stores` on a blocking thread and hands what it found to `found`. While a scan
    /// runs, `stores` waits instead, replacing any that waited before it. A scan that panics
    /// hands on nothing; the one waiting still runs. Called on the runtime.
    pub(super) fn ask(
        &self,
        stores: Vec<PathBuf>,
        mut found: impl FnMut(Vec<FoundConversation>) + Send + 'static,
    ) {
        {
            let mut queue = lock(&self.queue);
            if queue.running {
                queue.again = Some(stores);
                return;
            }
            queue.running = true;
        }
        let this = self.clone();
        tokio::spawn(async move {
            let mut stores = stores;
            loop {
                let scan = this.scan.clone();
                match tokio::task::spawn_blocking(move || scan(&stores)).await {
                    Ok(rows) => found(rows),
                    Err(e) => tracing::warn!("a scan of the conversations failed: {e}"),
                }
                let mut queue = lock(&this.queue);
                match queue.again.take() {
                    Some(next) => stores = next,
                    None => {
                        queue.running = false;
                        return;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc as std_mpsc;
    use std::time::Duration;

    use moa_core::UtcMs;
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum Event {
        Started(String),
        Found(String),
    }

    /// Scans that say when each starts, then wait for a go (a `/boom` store panics instead),
    /// and find one conversation named after the first store.
    fn gated() -> (
        Scans,
        mpsc::UnboundedSender<Event>,
        mpsc::UnboundedReceiver<Event>,
        std_mpsc::Sender<()>,
    ) {
        let (events, heard) = mpsc::unbounded_channel();
        let (go, gate) = std_mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let said = events.clone();
        let scans = Scans::with(move |stores| {
            let name = stores[0].display().to_string();
            let _ = said.send(Event::Started(name.clone()));
            assert_ne!(name, "/boom", "the scan panics");
            lock(&gate).recv().expect("a go");
            vec![FoundConversation {
                store: stores[0].clone(),
                id: "c".into(),
                folder: PathBuf::from("/w"),
                title: String::new(),
                last_used: UtcMs(0),
                transcript: stores[0].join("c.jsonl"),
            }]
        });
        (scans, events, heard, go)
    }

    fn ask(scans: &Scans, events: &mpsc::UnboundedSender<Event>, store: &str) {
        let events = events.clone();
        scans.ask(vec![PathBuf::from(store)], move |rows| {
            let name = rows[0].store.display().to_string();
            let _ = events.send(Event::Found(name));
        });
    }

    async fn next(heard: &mut mpsc::UnboundedReceiver<Event>) -> Event {
        timeout(Duration::from_secs(10), heard.recv())
            .await
            .expect("an event in time")
            .expect("the channel stays")
    }

    /// Nothing more within a while.
    async fn quiet(heard: &mut mpsc::UnboundedReceiver<Event>) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(heard.try_recv().ok(), None);
    }

    fn started(s: &str) -> Event {
        Event::Started(s.into())
    }

    fn found(s: &str) -> Event {
        Event::Found(s.into())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_scan_at_a_time_and_the_newest_asked_meanwhile_runs_after() {
        let (scans, events, mut heard, go) = gated();
        ask(&scans, &events, "/a");
        assert_eq!(next(&mut heard).await, started("/a"));
        // Two asks while `/a` runs: neither starts, and only the newer waits.
        ask(&scans, &events, "/b");
        ask(&scans, &events, "/c");
        quiet(&mut heard).await;

        go.send(()).unwrap();
        assert_eq!(next(&mut heard).await, found("/a"));
        assert_eq!(next(&mut heard).await, started("/c"));
        quiet(&mut heard).await;
        go.send(()).unwrap();
        assert_eq!(next(&mut heard).await, found("/c"));
        quiet(&mut heard).await;

        // Idle again: the next ask runs at once.
        ask(&scans, &events, "/d");
        assert_eq!(next(&mut heard).await, started("/d"));
        go.send(()).unwrap();
        assert_eq!(next(&mut heard).await, found("/d"));
        quiet(&mut heard).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_scan_that_panics_hands_on_nothing_and_the_next_still_runs() {
        let (scans, events, mut heard, go) = gated();
        ask(&scans, &events, "/boom");
        assert_eq!(next(&mut heard).await, started("/boom"));
        ask(&scans, &events, "/e");
        assert_eq!(next(&mut heard).await, started("/e"));
        go.send(()).unwrap();
        assert_eq!(next(&mut heard).await, found("/e"));
        quiet(&mut heard).await;
    }
}
