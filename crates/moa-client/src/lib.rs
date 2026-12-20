//! The client library behind `moactl` and the console: connect to a brain's daemon, start
//! it when it isn't running, and speak the line protocol.
//!
//! The client never touches `lock(b)` (the daemon's lock): it connects, and when nothing
//! answers it starts a daemon under the *start* lock and lets the daemon's own lock decide
//! who runs. A client's probe of `lock(b)` could make a daemon that launchd or another
//! client is starting meanwhile report "already running".

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use moa_core::config::BrainName;
use moa_core::op::{Done, Op};
use moa_core::state::CallerInfo;
use moa_platform::{Paths, PathsError, Spawner, ensure_private_dir, pid_alive};
use moa_proto::{
    Hello, HelloOk, Id, MAX_LINE, RpcError, ServerLine, SnapshotMsg, StatusOk, Subscribe, Topic,
    UpgradeOk, UpgradeParams, code, decode_server_line,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::time::{Instant, sleep, timeout, timeout_at};
use tokio_util::codec::{Framed, LinesCodec, LinesCodecError};

mod live;
pub use live::*;

/// How long a client whose upgrade's limit ran out waits for the daemon's `status`, to say what
/// the upgrade waits behind.
const STATUS_WAIT: Duration = Duration::from_millis(500);
/// How long a started daemon has to say `ready`.
const READY_WAIT: Duration = Duration::from_secs(10);
/// How long a daemon told to stop has to exit.
const EXIT_WAIT: Duration = Duration::from_secs(10);
const EXIT_POLL: Duration = Duration::from_millis(50);
/// How long to retry connecting to a daemon another starter holds the brain for: it may not
/// have bound its socket yet.
const BIND_WAIT: Duration = Duration::from_secs(2);
/// How long to read to the end of a connection after `shutdown`.
const CLOSE_WAIT: Duration = Duration::from_secs(5);
/// How long a client waits for a daemon to upgrade in place: moa may be finishing a turn.
pub const UPGRADE_WAIT: Duration = Duration::from_secs(30);

/// What to do when the daemon is a different build from this client.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnMismatch {
    /// Follow the upgrade policy (L1): a daemon whose program is now this build upgrades in
    /// place; one run by another install is left running and refused; one from before live
    /// updates is stopped and a fresh one started, once (a daemon that still doesn't match
    /// is an error).
    Restart,
    /// Keep it; the caller sees `hello().matched == false`.
    Accept,
}

#[derive(Clone, Debug)]
pub struct ClientOptions {
    pub paths: Paths,
    pub brain: BrainName,
    /// Who is saying hello (`moactl`, `console`).
    pub client: &'static str,
    pub caller: CallerInfo,
    /// The `moa` executable to start when no daemon answers; `None` never starts one.
    /// Pass [`own_exe`]: the path that was run, so the daemon follows it (L2), and never a
    /// `moactl` link, which isn't a daemon.
    pub autostart: Option<PathBuf>,
    pub on_mismatch: OnMismatch,
    /// This client's build id (`moa_platform::build_id()`), compared with the daemon's.
    pub build: String,
    /// How long `Restart` waits for a daemon upgrading in place ([`UPGRADE_WAIT`]).
    pub upgrade_wait: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the {0} brain's moa isn't running")]
    NotRunning(BrainName),
    /// What the daemon said when it couldn't start, with where its log is.
    #[error("couldn't start moa: {0}")]
    Start(String),
    /// The root folder doesn't exist: starting a daemon would bring it back, with a daemon
    /// in it that no one stops (L15).
    #[error("moa's folder {} is gone", .0.display())]
    RootGone(PathBuf),
    #[error("{0}")]
    Paths(#[from] PathsError),
    #[error("{}", .0.message)]
    Rpc(RpcError),
    #[error("{0}")]
    Io(#[from] io::Error),
    /// The connection ended while nothing was awaited.
    #[error("moa closed the connection")]
    Closed,
    /// The connection ended while a reply was awaited: the client can't know whether the
    /// operation ran. `wrote` is set when the request was a write: it may be saved already.
    #[error("{}", stopped_line(*.wrote))]
    Stopped { wrote: bool },
    /// The daemon's upgrade still waits for moa's turn to end (L4).
    #[error("moa is finishing a turn; it upgrades right after. Try again in a moment.")]
    StillInTurn,
    /// The same, behind a question of moa's agent that waits for you.
    #[error(
        "a question is waiting for you since {since}; answer it in moa's window, and moa \
         upgrades right after. Try again in a moment."
    )]
    StillAsking { since: String },
    /// The daemon's upgrade didn't finish in the time given, though moa wasn't in a turn.
    #[error("moa didn't finish upgrading within {} s", .0.as_secs())]
    UpgradeUnfinished(Duration),
    /// The daemon stopped during its upgrade: its next build didn't start (L7).
    #[error("moa stopped while upgrading; run the command again to start it")]
    UpgradeStopped,
}

/// How a daemon came back from an upgrade ([`Client::await_upgrade`]), connected.
pub enum Upgraded {
    /// The same process, on the build its program has now.
    InPlace(Client),
    /// Another process answered: the daemon restarted rather than upgraded in place.
    Restarted(Client),
}

fn stopped_line(wrote: bool) -> &'static str {
    if wrote {
        "moa stopped before answering; it may have saved that, so check before trying again"
    } else {
        "moa stopped before answering; try again"
    }
}

/// Whether the daemon stopped under a request: it refused it as stopping (its core had
/// already stopped), or the connection ended before its reply.
fn stopped_under(e: &ClientError) -> bool {
    match e {
        ClientError::Stopped { .. } => true,
        ClientError::Rpc(e) => e.code == code::STOPPING,
        _ => false,
    }
}

/// The first line a daemon started with `--notify-ready` prints.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ReadyLine {
    Ready,
    /// Another daemon holds the brain (or this one died silently): connect to that one.
    TryAgain,
    Failed(String),
}

/// `ready`; `already running` or no line at all; `error: <why>`.
pub fn read_ready(first_line: Option<&str>) -> ReadyLine {
    match first_line.map(str::trim_end) {
        Some("ready") => ReadyLine::Ready,
        Some("already running") | None => ReadyLine::TryAgain,
        Some(line) => ReadyLine::Failed(line.strip_prefix("error: ").unwrap_or(line).to_string()),
    }
}

/// The environment a started daemon gets (D17). `HOME` (and `MOA_ROOT` when sandboxed) come
/// from `paths`; neither is copied from the parent. Of the parent's, only what the daemon
/// needs survives: `PATH`, `USER`, `LANG`, `LC_*`, `MOA_LOG`, `TMPDIR` (as it is, for moa's
/// agent's temp files; the socket fallback ignores it, L11), `TMUX_TMPDIR` (so both sides
/// find the same tmux socket), `TZDIR` (where the zone database is, when it isn't in the usual place, as
/// on NixOS); `NEXTEST` (set only by the test runner, so a daemon a test starts keeps L8's
/// tripwire); `TZ` only when sandboxed (a real home has the system zone); `MOA_AGENT_HOME`
/// (the parent's real `HOME`, when it is a full path other than the sandbox) only when
/// sandboxed, for moa's agent's login. A real home needs nothing more: the switch flag
/// opens it (L8).
pub fn daemon_env(
    parent: impl Iterator<Item = (OsString, OsString)>,
    paths: &Paths,
) -> Vec<(OsString, OsString)> {
    let sandboxed = paths.is_sandboxed();
    let mut env: Vec<(OsString, OsString)> = vec![("HOME".into(), paths.home().into())];
    if sandboxed {
        env.push(("MOA_ROOT".into(), paths.home().into()));
    }
    let mut real_home = None;
    env.extend(parent.filter(|(k, v)| match k.to_str() {
        Some(
            "PATH" | "USER" | "LANG" | "MOA_LOG" | "TMUX_TMPDIR" | "TZDIR" | "TMPDIR" | "NEXTEST",
        ) => true,
        Some("TZ") => sandboxed,
        Some("HOME") => {
            let home = Path::new(v);
            if sandboxed && home.is_absolute() && home != paths.home() {
                real_home = Some(v.clone());
            }
            false
        }
        Some(k) => k.starts_with("LC_"),
        None => false,
    }));
    env.extend(real_home.map(|h| ("MOA_AGENT_HOME".into(), h)));
    env
}

/// This moa's program, for [`ClientOptions::autostart`] (L2): the path it was run as, links
/// kept (`moa_platform::invoked_exe`), so a daemon started through a profile link follows
/// that link across upgrades. Run as `moactl`, it is the `moa` beside it when that is this
/// same program (`moactl daemon` isn't the daemon), else this program's real path.
pub fn own_exe() -> io::Result<PathBuf> {
    let real = || -> io::Result<PathBuf> { std::fs::canonicalize(std::env::current_exe()?) };
    let ran = moa_platform::invoked_exe();
    if !ran.is_absolute() {
        return real();
    }
    if ran.file_name().is_some_and(|n| n == "moactl") {
        let moa = ran.with_file_name("moa");
        let real = real()?;
        return Ok(match std::fs::canonicalize(&moa) {
            Ok(m) if m == real => moa,
            _ => real,
        });
    }
    Ok(ran)
}

/// Whether an I/O error means the other end has gone.
fn is_gone(e: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
    matches!(
        e.kind(),
        UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe
    )
}

fn invalid(what: impl std::fmt::Display) -> ClientError {
    ClientError::Io(io::Error::new(io::ErrorKind::InvalidData, what.to_string()))
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, ClientError> {
    serde_json::from_value(value)
        .map_err(|e| invalid(format!("moa sent a reply this client can't read: {e}")))
}

/// When the oldest question moa's agent holds for you was asked, as the daemon's `status`
/// says it; `None` when it names none, or doesn't answer in [`STATUS_WAIT`] (an upgrade's
/// daemon may be busy winding down).
async fn question_since(wire: &mut Wire) -> Option<String> {
    let status = timeout(STATUS_WAIT, wire.request("status", json!({})))
        .await
        .ok()?
        .ok()?;
    decode::<StatusOk>(status).ok()?.asking_since
}

/// What a failed write means: a gone daemon never got the request.
fn write_error(e: LinesCodecError) -> ClientError {
    match e {
        LinesCodecError::Io(e) if is_gone(&e) => ClientError::Stopped { wrote: false },
        LinesCodecError::Io(e) => e.into(),
        e => invalid(e),
    }
}

/// A line read from the connection, or `None` when it has ended.
fn server_line(
    next: Option<Result<String, LinesCodecError>>,
) -> Result<Option<ServerLine>, ClientError> {
    match next {
        None => Ok(None),
        Some(Ok(line)) => decode_server_line(&line).map(Some).map_err(|e| {
            invalid(format!(
                "moa sent something that isn't a reply: {}",
                e.message
            ))
        }),
        Some(Err(LinesCodecError::Io(e))) if is_gone(&e) => Ok(None),
        Some(Err(LinesCodecError::Io(e))) => Err(e.into()),
        Some(Err(e)) => Err(invalid(e)),
    }
}

/// The line protocol over one connection.
struct Wire {
    framed: Framed<UnixStream, LinesCodec>,
    next: i64,
    /// Notices read while a reply was awaited, for `next_notice`.
    notices: VecDeque<(String, Value)>,
}

impl Wire {
    fn new(stream: UnixStream) -> Wire {
        Wire {
            framed: Framed::new(stream, LinesCodec::new_with_max_length(MAX_LINE)),
            next: 0,
            notices: VecDeque::new(),
        }
    }

    /// A request's line, with the next id.
    fn request_line(&mut self, method: &str, params: Value) -> (Id, String) {
        self.next += 1;
        let id = Id::Num(self.next);
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        (id, line.to_string())
    }

    /// An op's request line, with the next id.
    fn op_line(&mut self, op: &Op) -> Result<(Id, String), ClientError> {
        let mut wire = serde_json::to_value(op).map_err(io::Error::other)?;
        let method = wire["method"].as_str().unwrap_or_default().to_string();
        let params = wire["params"].take();
        Ok(self.request_line(&method, params))
    }

    /// Writes a request and returns its id.
    async fn send(&mut self, method: &str, params: Value) -> Result<Id, ClientError> {
        let (id, line) = self.request_line(method, params);
        self.write(id, line).await
    }

    /// Writes an op as a request and returns its id.
    async fn send_op(&mut self, op: &Op) -> Result<Id, ClientError> {
        let (id, line) = self.op_line(op)?;
        self.write(id, line).await
    }

    /// Writes a request's line and hands back its id.
    async fn write(&mut self, id: Id, line: String) -> Result<Id, ClientError> {
        self.framed.send(line).await.map_err(write_error)?;
        Ok(id)
    }

    /// The next line, or `None` when the connection has ended.
    async fn read(&mut self) -> Result<Option<ServerLine>, ClientError> {
        server_line(self.framed.next().await)
    }

    /// Sends a request and waits for the reply that carries its id; notices that arrive
    /// meanwhile are kept for `next_notice`.
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, ClientError> {
        let id = self.send(method, params).await?;
        self.reply(id).await
    }

    /// Waits for the reply that carries `id`, keeping the notices that arrive meanwhile.
    async fn reply(&mut self, id: Id) -> Result<Value, ClientError> {
        loop {
            match self.read().await? {
                None => return Err(ClientError::Stopped { wrote: false }),
                Some(ServerLine::Result { id: got, value }) if got == id => return Ok(value),
                Some(ServerLine::Error { id: got, error })
                    if got.as_ref().is_none_or(|g| *g == id) =>
                {
                    return Err(ClientError::Rpc(error));
                }
                Some(ServerLine::Notice { method, params }) => {
                    self.notices.push_back((method, params));
                }
                Some(_) => {}
            }
        }
    }

    /// Sends `shutdown` and reads to the end of the connection: the daemon closes it after
    /// replying, so an end of stream is the expected answer. An error line is the daemon
    /// refusing; a connection that stays open is an error too.
    async fn stop(&mut self) -> Result<(), ClientError> {
        match self.send("shutdown", json!({})).await {
            Ok(_) | Err(ClientError::Stopped { .. }) => {}
            Err(e) => return Err(e),
        }
        let mut refusal = None;
        let to_the_end = async {
            loop {
                match self.read().await {
                    Ok(Some(ServerLine::Error { error, .. })) => refusal = Some(error),
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => break,
                }
            }
        };
        if timeout(CLOSE_WAIT, to_the_end).await.is_err() {
            return Err(ClientError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "moa didn't hang up within 5 s",
            )));
        }
        refusal.map_or(Ok(()), |e| Err(ClientError::Rpc(e)))
    }
}

/// Waits until `pid` has exited, for up to `limit`. Whether it has.
async fn wait_for_exit(pid: u32, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while pid_alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        sleep(EXIT_POLL).await;
    }
    true
}

pub struct Client {
    wire: Wire,
    hello: HelloOk,
    /// How it connected: what reaching the daemon again after an upgrade takes.
    opts: ClientOptions,
    /// It follows topics: a new connection wouldn't, so it never takes one.
    subscribed: bool,
}

impl Client {
    /// Connects to the brain's daemon, starting it when `autostart` is set and nothing is
    /// running (D1, D2), and says hello.
    pub async fn connect(opts: ClientOptions) -> Result<Client, ClientError> {
        let mut restarted = false;
        loop {
            let stream = connect_or_start(&opts).await?;
            let client = Client::greet(stream, &opts).await?;
            if client.hello.matched || opts.on_mismatch == OnMismatch::Accept {
                return Ok(client);
            }
            // Only tests reach this: every caller that restarts passes `autostart`.
            if opts.autostart.is_none() {
                // Stopping a daemon this client can't start again would just take moa down.
                return Err(ClientError::Rpc(RpcError {
                    code: code::BUILD_MISMATCH,
                    message: "moa is running a different build; stop it with: moa shutdown".into(),
                }));
            }
            if restarted {
                return Err(ClientError::Rpc(RpcError {
                    code: code::BUILD_MISMATCH,
                    message: "moa was restarted and is still a different build".into(),
                }));
            }
            match client.follow_policy(&opts).await? {
                Some(client) => return Ok(client),
                // A daemon from before live updates stopped: start this build's, once.
                None => restarted = true,
            }
        }
    }

    /// L1, for a daemon on another build: asks it to upgrade if its program is no longer
    /// the build it runs, and waits for it to come back on this build. A daemon run by
    /// another install (it isn't stale, or came back on another build) is left running and
    /// refused, as is one already on the build this client's program was replaced by while
    /// it ran ([`refusal`]). `None` once a daemon from before live updates has stopped for a
    /// restart.
    async fn follow_policy(mut self, opts: &ClientOptions) -> Result<Option<Client>, ClientError> {
        let Some(ok) = self.ask_upgrade(true).await? else {
            self.stop_for_restart(opts).await?;
            return Ok(None);
        };
        if !ok.upgrading {
            let exe = ok.exe.or_else(|| self.hello.exe.clone());
            return Err(refusal(opts, &self.hello.build, exe));
        }
        let (Upgraded::InPlace(back) | Upgraded::Restarted(back)) = self
            .await_upgrade(ok.waiting_for_moa, opts.upgrade_wait)
            .await?;
        if back.hello.build != opts.build {
            return Err(refusal(opts, &back.hello.build, back.hello.exe.clone()));
        }
        Ok(Some(back))
    }

    async fn greet(stream: UnixStream, opts: &ClientOptions) -> Result<Client, ClientError> {
        let mut wire = Wire::new(stream);
        let hello = Hello {
            client: opts.client.to_string(),
            build: opts.build.clone(),
            caller: opts.caller.clone(),
        };
        let params = serde_json::to_value(&hello).map_err(io::Error::other)?;
        let hello = decode(wire.request("hello", params).await?)?;
        Ok(Client {
            wire,
            hello,
            opts: opts.clone(),
            subscribed: false,
        })
    }

    /// Asks a daemon from before live updates to stop for a restart and waits until its
    /// process is gone: a `shutdown`, which every daemon takes.
    async fn stop_for_restart(mut self, opts: &ClientOptions) -> Result<(), ClientError> {
        let pid = self.hello.pid;
        self.wire.stop().await?;
        drop(self);
        if !wait_for_exit(pid, EXIT_WAIT).await {
            return Err(start_error(
                &opts.paths,
                &opts.brain,
                "the old moa didn't stop within 10 s",
            ));
        }
        Ok(())
    }

    /// Connects to a daemon something else is starting (the service manager, at `moa
    /// switch`'s step 6) and says hello: tries again while no socket answers, for up to
    /// `limit`, as a start that found another starter does. Never starts one; nothing
    /// answering in time is [`ClientError::NotRunning`].
    pub async fn connect_started(
        opts: ClientOptions,
        limit: Duration,
    ) -> Result<Client, ClientError> {
        let sock = opts.paths.socket(opts.brain.as_str())?;
        let stream = connect_soon(&sock, limit).await.map_err(|e| {
            if is_absent(&e) {
                ClientError::NotRunning(opts.brain.clone())
            } else {
                e.into()
            }
        })?;
        Client::greet(stream, &opts).await
    }

    pub fn hello(&self) -> &HelloOk {
        &self.hello
    }

    /// Asks the daemon to upgrade in place (L1): always, or, with `if_stale`, only when its
    /// program is no longer the build it runs. `None` from a daemon from before live
    /// updates: a bare `upgrade` (`if_stale` false, sent as `{}`) is a stop to it, and it is
    /// stopping; one with `if_stale` it refuses (`INVALID_PARAMS`), and it still runs.
    pub async fn ask_upgrade(&mut self, if_stale: bool) -> Result<Option<UpgradeOk>, ClientError> {
        let params = serde_json::to_value(UpgradeParams { if_stale }).map_err(io::Error::other)?;
        match self.wire.request("upgrade", params).await {
            Ok(reply) => match serde_json::from_value::<UpgradeOk>(reply.clone()) {
                Ok(ok) => Ok(Some(ok)),
                // A daemon from before live updates answers a bare `upgrade` with `{}`.
                Err(_) if reply.is_object() && reply.get("upgrading").is_none() => Ok(None),
                Err(e) => Err(invalid(format!(
                    "moa sent a reply this client can't read: {e}"
                ))),
            },
            Err(ClientError::Rpc(e)) if e.code == code::INVALID_PARAMS => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// After the daemon said it is upgrading (`waiting_for_moa` as it said): waits, up to
    /// `limit` ([`UPGRADE_WAIT`]), for its next image, and says hello to it. The old image
    /// ends this connection once it has wound down, between moa's turns; the socket stays
    /// open across the upgrade, and a connection made after that waits in its backlog for
    /// the next image. Errors: [`ClientError::StillInTurn`] when moa's turn outlasts `limit`,
    /// [`ClientError::UpgradeUnfinished`] when the upgrade does without one, and
    /// [`ClientError::UpgradeStopped`] when no next image came.
    pub async fn await_upgrade(
        self,
        waiting_for_moa: bool,
        limit: Duration,
    ) -> Result<Upgraded, ClientError> {
        let deadline = Instant::now() + limit;
        let pid = self.hello.pid;
        let Client { mut wire, opts, .. } = self;
        let ended = timeout_at(deadline, async {
            while let Ok(Some(_)) = wire.read().await {}
        })
        .await;
        if ended.is_err() {
            return Err(match waiting_for_moa {
                true => match question_since(&mut wire).await {
                    Some(since) => ClientError::StillAsking { since },
                    None => ClientError::StillInTurn,
                },
                false => ClientError::UpgradeUnfinished(limit),
            });
        }
        drop(wire);
        let sock = opts.paths.socket(opts.brain.as_str())?;
        let left = deadline.saturating_duration_since(Instant::now());
        // Nothing listening (for a moment, in case another starter raced in) is a daemon
        // that stopped.
        let stream = connect_soon(&sock, left.min(BIND_WAIT))
            .await
            .map_err(upgrade_error)?;
        let client = match timeout_at(deadline, Client::greet(stream, &opts)).await {
            Ok(Ok(client)) => client,
            // The process went with the connection waiting for it.
            Ok(Err(ClientError::Stopped { .. })) => return Err(ClientError::UpgradeStopped),
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(ClientError::UpgradeUnfinished(limit)),
        };
        Ok(if client.hello.pid == pid {
            Upgraded::InPlace(client)
        } else {
            Upgraded::Restarted(client)
        })
    }

    /// Sends `op` and waits for its reply. When the daemon stops under it (refusing it as
    /// stopping, or ending the connection) and comes back as the same process, it upgraded
    /// in place, and `op` is sent once more, to the new image ([`Client::rejoin`]). A refusal
    /// as stopping means its core never ran `op`; a connection that ended before the reply
    /// does not (a reply cut off mid-write was run), so a write is sent again only after a
    /// refusal.
    pub async fn call(&mut self, op: Op) -> Result<Done, ClientError> {
        match self.call_once(&op).await {
            Err(e)
                if stopped_under(&e)
                    && !matches!(e, ClientError::Stopped { wrote: true })
                    && self.rejoin().await =>
            {
                self.call_once(&op).await
            }
            done => done,
        }
    }

    async fn call_once(&mut self, op: &Op) -> Result<Done, ClientError> {
        // A send that failed never reached the daemon; only a missing reply leaves a write
        // in doubt.
        let id = self.wire.send_op(op).await?;
        let reply = match self.wire.reply(id).await {
            Err(ClientError::Stopped { .. }) => {
                return Err(ClientError::Stopped { wrote: op.writes() });
            }
            reply => reply?,
        };
        decode(reply)
    }

    /// `status`, sent again to the new image of a daemon that upgraded under it, as
    /// [`Client::call`] does.
    pub async fn status(&mut self) -> Result<StatusOk, ClientError> {
        match self.wire.request("status", json!({})).await {
            Err(e) if stopped_under(&e) && self.rejoin().await => {
                decode(self.wire.request("status", json!({})).await?)
            }
            reply => decode(reply?),
        }
    }

    /// After the daemon stopped under a request: connects again (the socket stays open
    /// across an upgrade, so this waits in its backlog for the new image) and says hello.
    /// `true`, with this client now on the new connection, when the same process answers:
    /// it upgraded in place. Otherwise (it stopped, or another daemon answers) nothing
    /// changes. Never for a client that follows topics.
    async fn rejoin(&mut self) -> bool {
        if self.subscribed {
            return false;
        }
        let Ok(sock) = self.opts.paths.socket(self.opts.brain.as_str()) else {
            return false;
        };
        // Once: the socket stays open across an upgrade, so nothing listening is a daemon
        // that stopped.
        let Ok(stream) = UnixStream::connect(&sock).await else {
            return false;
        };
        let accept = |new: &Client| {
            new.hello.pid == self.hello.pid
                && (new.hello.matched || self.opts.on_mismatch == OnMismatch::Accept)
        };
        match timeout(self.opts.upgrade_wait, Client::greet(stream, &self.opts)).await {
            Ok(Ok(new)) if accept(&new) => {
                *self = new;
                true
            }
            _ => false,
        }
    }

    /// Asks the daemon to stop and returns once its process has exited. An error when the
    /// daemon refuses or is still running after 10 s.
    pub async fn shutdown(&mut self) -> Result<(), ClientError> {
        self.shutdown_within(EXIT_WAIT).await
    }

    async fn shutdown_within(&mut self, limit: Duration) -> Result<(), ClientError> {
        let pid = self.hello.pid;
        self.wire.stop().await?;
        if wait_for_exit(pid, limit).await {
            Ok(())
        } else {
            Err(ClientError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "moa didn't stop within 10 s",
            )))
        }
    }

    /// Follows `topics`: the full snapshot now, then `patch`, `snapshot` and `event` notices
    /// through [`Client::next_notice`].
    pub async fn subscribe(&mut self, topics: &[Topic]) -> Result<SnapshotMsg, ClientError> {
        let params = Subscribe {
            topics: topics.to_vec(),
            since: None,
        };
        let params = serde_json::to_value(&params).map_err(io::Error::other)?;
        self.subscribed = true;
        decode(self.wire.request("subscribe", params).await?)
    }

    /// The next notice: its method (`patch`, `snapshot`, `event`) and params.
    pub async fn next_notice(&mut self) -> Result<(String, Value), ClientError> {
        if let Some(n) = self.wire.notices.pop_front() {
            return Ok(n);
        }
        loop {
            match self.wire.read().await? {
                None => return Err(ClientError::Closed),
                Some(ServerLine::Notice { method, params }) => return Ok((method, params)),
                Some(_) => {}
            }
        }
    }
}

/// L1's refusal of a daemon on another build that isn't upgrading to this client's (it is
/// current, or came back on another build). The client's program is `autostart` (its own:
/// [`own_exe`], taken at startup, or a switch's `--exe`, checked to be this build), else the
/// path it was run as.
///
/// - The daemon runs that program (`daemon_exe` is it, or the program holds the daemon's
///   build, `daemon_build`), and the program no longer holds this client's build (or can't
///   be read, being replaced): it was replaced while this client ran, the daemon follows
///   it, and this client is the outdated one.
/// - The daemon runs that program while it still holds this client's build: another build
///   of it runs the brain, to be stopped.
/// - Otherwise the daemon runs `daemon_exe`, another install.
fn refusal(opts: &ClientOptions, daemon_build: &str, daemon_exe: Option<String>) -> ClientError {
    let ours = our_exe(opts);
    let canonical = moa_platform::canonical;
    let now = moa_platform::build_id_of(&ours);
    // A build id hashes its program's real path: equal ids are the same file. The path is
    // compared too, for a program that can't be read while it is being replaced.
    let on_ours = daemon_exe
        .as_ref()
        .is_some_and(|t| canonical(Path::new(t)) == canonical(&ours))
        || now.as_ref().is_ok_and(|b| b == daemon_build);
    let changed = !now.as_ref().is_ok_and(|b| *b == opts.build);
    let (b, shown) = (opts.brain.as_str(), ours.display());
    let message = match (on_ours, changed) {
        (true, true) => format!(
            "moa: this moa ({shown}) was replaced by a new build while it ran, and brain '{b}' \
             runs that build now. Run the command again."
        ),
        (true, false) => {
            format!(
                "moa: brain '{b}' is run by another build of {shown}; stop it first: moa shutdown"
            )
        }
        (false, _) => return another_install(opts, daemon_exe),
    };
    build_mismatch(message)
}

/// The program this client starts, or else the one it was run as.
fn our_exe(opts: &ClientOptions) -> PathBuf {
    opts.autostart
        .clone()
        .unwrap_or_else(moa_platform::invoked_exe)
}

/// The brain's daemon runs `daemon_exe`, another install than this client's.
fn another_install(opts: &ClientOptions, daemon_exe: Option<String>) -> ClientError {
    let theirs = daemon_exe.unwrap_or_else(|| "another moa".into());
    let ours = our_exe(opts);
    build_mismatch(format!(
        "moa: brain '{}' is run by {theirs}; this moa is {}. Use that one, or stop the daemon \
         first: moa shutdown",
        opts.brain.as_str(),
        ours.display()
    ))
}

/// L1's refusal, worded by `message`.
fn build_mismatch(message: String) -> ClientError {
    ClientError::Rpc(RpcError {
        code: code::BUILD_MISMATCH,
        message,
    })
}

fn start_error(paths: &Paths, brain: &BrainName, line: &str) -> ClientError {
    let log = paths.stderr_log(brain.as_str());
    ClientError::Start(format!("{line} (log: {})", log.display()))
}

/// What a failed connect to the next image means: nothing listening is a daemon that
/// stopped while upgrading. So is a connect reset (`ECONNRESET`): the old image closed its
/// listener with this connect still in its backlog, and no next image took the socket.
fn upgrade_error(e: io::Error) -> ClientError {
    if is_absent(&e) || is_gone(&e) {
        return ClientError::UpgradeStopped;
    }
    e.into()
}

fn is_absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

/// A connection to the daemon, which is started first when `opts` allow and none answers.
async fn connect_or_start(opts: &ClientOptions) -> Result<UnixStream, ClientError> {
    let sock = opts.paths.socket(opts.brain.as_str())?;
    match UnixStream::connect(&sock).await {
        Ok(s) => return Ok(s),
        Err(e) if is_absent(&e) => {}
        Err(e) => return Err(e.into()),
    }
    let Some(exe) = &opts.autostart else {
        return Err(ClientError::NotRunning(opts.brain.clone()));
    };
    start(opts, exe, &sock).await
}

/// Starts the daemon under the start lock, so clients starting at once launch one.
async fn start(opts: &ClientOptions, exe: &Path, sock: &Path) -> Result<UnixStream, ClientError> {
    let (paths, brain) = (&opts.paths, &opts.brain);
    let b = brain.as_str();
    paths.check_live()?;
    // A user's root always exists; one that is gone was a test's, and making the run
    // folder would bring it back with a daemon no one stops.
    let gone = || ClientError::RootGone(paths.home().to_path_buf());
    let root = root_id(paths.home()).ok_or_else(gone)?;
    ensure_private_dir(&paths.run_dir())?;
    ensure_private_dir(&paths.log_dir())?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(paths.start_lock(b))?;
    // `lock` blocks while another client is starting the daemon.
    let _lock = tokio::task::spawn_blocking(move || lock.lock().map(|()| lock))
        .await
        .map_err(io::Error::other)??;
    // The root may have gone while we waited (a test's teardown holds the start lock while
    // it removes it), or gone and come back by our own `ensure_private_dir`: either way the
    // lock we hold is on a removed file, and a daemon started now would be no one's.
    if root_id(paths.home()) != Some(root) {
        return Err(gone());
    }

    // Whoever held the lock before us may have started it.
    match UnixStream::connect(sock).await {
        Ok(s) => return Ok(s),
        Err(e) if is_absent(&e) => {}
        Err(e) => return Err(e.into()),
    }

    let stderr = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(paths.stderr_log(b))?;
    let mut cmd = Command::new(exe);
    // The daemon runs, watches and upgrades into the path it was started from (L2).
    cmd.args(["daemon", "--brain", b, "--notify-ready"])
        .env_clear()
        .envs(daemon_env(std::env::vars_os(), paths))
        .env("MOA_EXE", exe)
        .current_dir(paths.state_dir())
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(stderr);
    let mut child = Spawner
        .spawn(&mut cmd)
        .map_err(|e| start_error(paths, brain, &format!("{}: {e}", exe.display())))?;
    let stdout = child
        .stdout
        .take()
        .map(tokio::process::ChildStdout::from_std);
    // The daemon outlives this call (and maybe this process); reaping it keeps a zombie
    // from looking alive to `pid_alive` here.
    std::thread::spawn(move || drop(child.wait()));

    let mut first = String::new();
    if let Some(stdout) = stdout.transpose()? {
        match timeout(READY_WAIT, BufReader::new(stdout).read_line(&mut first)).await {
            Ok(_) => {}
            Err(_) => {
                return Err(start_error(
                    paths,
                    brain,
                    "it didn't say it was ready within 10 s",
                ));
            }
        }
    }
    let first = (!first.is_empty()).then_some(first.as_str());
    match read_ready(first) {
        ReadyLine::Failed(line) => Err(start_error(paths, brain, &line)),
        ReadyLine::Ready => Ok(UnixStream::connect(sock).await?),
        // Another daemon holds the brain; it may still be binding its socket.
        ReadyLine::TryAgain => connect_soon(sock, BIND_WAIT)
            .await
            .map_err(|e| start_error(paths, brain, &format!("it didn't answer: {e}"))),
    }
}

/// The root folder's identity (device and inode), or `None` when it isn't a folder: a root
/// removed and made again has a new one.
fn root_id(root: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(root)
        .ok()
        .filter(std::fs::Metadata::is_dir)
        .map(|m| (m.dev(), m.ino()))
}

/// Connects, retrying while nothing listens yet, for up to `limit`.
async fn connect_soon(sock: &Path, limit: Duration) -> io::Result<UnixStream> {
    let deadline = Instant::now() + limit;
    loop {
        match UnixStream::connect(sock).await {
            Err(e) if is_absent(&e) && Instant::now() < deadline => sleep(EXIT_POLL).await,
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use moa_platform::Paths;
    use moa_proto::{Incoming, encode_result};
    use tokio::net::UnixListener;
    use tokio::sync::mpsc;

    use super::*;

    /// L1: a daemon that runs this client's own program on another build, and isn't
    /// upgrading, is never "another install", even while that file can't be read (it is
    /// being replaced, so no build id names it): the program changed while this client ran.
    #[test]
    fn a_daemon_on_our_own_program_is_never_another_install() {
        let dir = tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap();
        let exe = dir.path().join("bin/moa");
        let opts = ClientOptions {
            paths: Paths::with_root(dir.path()),
            brain: BrainName::default_brain(),
            client: "test",
            caller: CallerInfo::default(),
            autostart: Some(exe.clone()),
            on_mismatch: OnMismatch::Restart,
            build: "old".into(),
            upgrade_wait: UPGRADE_WAIT,
        };
        // The daemon names the same program by its real path.
        let theirs = moa_platform::canonical(&exe).display().to_string();
        let line = refusal(&opts, "new", Some(theirs)).to_string();
        assert_eq!(
            line,
            format!(
                "moa: this moa ({}) was replaced by a new build while it ran, and brain \
                 'default' runs that build now. Run the command again.",
                exe.display()
            )
        );
        // A daemon on another program is another install's.
        let line = refusal(&opts, "new", Some("/elsewhere/moa".into())).to_string();
        assert!(line.contains("is run by /elsewhere/moa"), "{line}");
        // One that names no program is too.
        let line = refusal(&opts, "new", None).to_string();
        assert!(line.contains("is run by another moa"), "{line}");
    }

    /// L1: "replaced while it ran" needs evidence that it was: this client's program no
    /// longer holds its build. A daemon on that same program, on another build, while the
    /// program still holds this client's build, is told as just that, and to stop it.
    #[test]
    fn our_program_unchanged_is_never_said_to_be_replaced() {
        let dir = tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap();
        let exe = dir.path().join("moa");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        let opts = ClientOptions {
            paths: Paths::with_root(dir.path()),
            brain: BrainName::default_brain(),
            client: "test",
            caller: CallerInfo::default(),
            autostart: Some(exe.clone()),
            on_mismatch: OnMismatch::Restart,
            build: moa_platform::build_id_of(&exe).unwrap(),
            upgrade_wait: UPGRADE_WAIT,
        };
        let theirs = Some(exe.display().to_string());
        let line = refusal(&opts, "another", theirs).to_string();
        assert_eq!(
            line,
            format!(
                "moa: brain 'default' is run by another build of {}; stop it first: moa \
                 shutdown",
                exe.display()
            )
        );
    }

    #[test]
    fn the_ready_line() {
        assert_eq!(read_ready(Some("ready")), ReadyLine::Ready);
        assert_eq!(read_ready(Some("already running")), ReadyLine::TryAgain);
        assert_eq!(read_ready(None), ReadyLine::TryAgain);
        assert_eq!(
            read_ready(Some("error: moa.toml: bad")),
            ReadyLine::Failed("moa.toml: bad".into())
        );
    }

    fn parent() -> Vec<(OsString, OsString)> {
        [
            ("MOA_SESSION", "7"),
            ("CLAUDE_CONFIG_DIR", "/x"),
            ("TMUX", "/t,1,0"),
            ("TMUX_PANE", "%1"),
            ("TZ", "UTC"),
            ("MOA_REAL_HOME", "1"),
            ("HOME", "/real"),
            ("MOA_ROOT", "/elsewhere"),
            ("TMPDIR", "/parent/tmp"),
            ("PATH", "/bin"),
            ("LC_ALL", "C"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect()
    }

    fn sorted(env: Vec<(OsString, OsString)>) -> Vec<String> {
        let mut v: Vec<String> = env
            .into_iter()
            .map(|(k, v)| format!("{}={}", k.to_string_lossy(), v.to_string_lossy()))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn the_daemon_gets_a_clean_env() {
        let sandboxed = Paths::with_root(Path::new("/r"));
        assert_eq!(
            sorted(daemon_env(parent().into_iter(), &sandboxed)),
            [
                "HOME=/r",
                "LC_ALL=C",
                "MOA_AGENT_HOME=/real",
                "MOA_ROOT=/r",
                "PATH=/bin",
                "TMPDIR=/parent/tmp",
                "TZ=UTC"
            ]
        );
        // L8: the old `MOA_REAL_HOME` in the parent's is dropped like any other: the flag
        // file is what opens the real home now.
        let real = Paths::from_vars(None, Some("/home/u".into()), 501).unwrap();
        assert_eq!(
            sorted(daemon_env(parent().into_iter(), &real)),
            [
                "HOME=/home/u",
                "LC_ALL=C",
                "PATH=/bin",
                "TMPDIR=/parent/tmp"
            ]
        );
    }

    /// The parent's `TMPDIR` passes through as it is, for moa's agent's own temp files,
    /// and the daemon's socket doesn't depend on it (L11): none is set when the parent has
    /// none.
    #[test]
    fn daemon_env_passes_tmpdir_through() {
        for paths in [
            Paths::with_root(Path::new("/r")),
            Paths::from_vars(None, Some("/home/u".into()), 501).unwrap(),
        ] {
            let env = sorted(daemon_env(parent().into_iter(), &paths));
            assert!(env.contains(&"TMPDIR=/parent/tmp".to_string()), "{env:?}");
            let mut without = parent();
            without.retain(|(k, _)| k != "TMPDIR");
            let env = sorted(daemon_env(without.into_iter(), &paths));
            assert!(!env.iter().any(|e| e.starts_with("TMPDIR=")), "{env:?}");
        }
        let long = format!("/tmp/{}", "a".repeat(100));
        let x = Paths::from_vars(Some(long.into()), None, 501).unwrap();
        let s = x.socket("default").unwrap();
        assert!(s.starts_with("/tmp/moa-501/"), "{}", s.display());
    }

    /// A sandbox's agent gets the real home (when it is a full path other than the root);
    /// nothing else does.
    #[test]
    fn daemon_env_passes_the_real_home_only_to_a_sandbox() {
        let with_home = |home: &str| {
            let mut p = parent();
            p.retain(|(k, _)| k != "HOME");
            p.push(("HOME".into(), home.into()));
            p.into_iter()
        };
        let has = |env: &[String]| env.iter().any(|e| e.starts_with("MOA_AGENT_HOME="));
        let sandboxed = Paths::with_root(Path::new("/r"));
        let env = sorted(daemon_env(with_home("/real"), &sandboxed));
        assert!(env.contains(&"MOA_AGENT_HOME=/real".to_string()), "{env:?}");
        assert!(env.contains(&"HOME=/r".to_string()), "{env:?}");
        assert!(!has(&sorted(daemon_env(with_home("/r"), &sandboxed))));
        assert!(!has(&sorted(daemon_env(with_home("rel"), &sandboxed))));
        let real = Paths::from_vars(None, Some("/home/u".into()), 501).unwrap();
        assert!(!has(&sorted(daemon_env(with_home("/real"), &real))));
    }

    /// L8: a daemon a test starts keeps the tripwire, which keys off the runner's `NEXTEST`;
    /// outside the runner there is none to pass.
    #[test]
    fn daemon_env_passes_nextest() {
        for paths in [
            Paths::with_root(Path::new("/r")),
            Paths::from_vars(None, Some("/home/u".into()), 501).unwrap(),
        ] {
            let mut p = parent();
            p.push(("NEXTEST".into(), "1".into()));
            let env = sorted(daemon_env(p.into_iter(), &paths));
            assert!(env.contains(&"NEXTEST=1".to_string()), "{env:?}");
            let env = sorted(daemon_env(parent().into_iter(), &paths));
            assert!(!env.iter().any(|e| e.starts_with("NEXTEST=")), "{env:?}");
        }
    }

    /// T20: with `-L` names, the daemon and the front door must find the same tmux socket.
    #[test]
    fn daemon_env_passes_tmux_tmpdir() {
        let parent = || {
            let mut p = parent();
            p.push(("TMUX_TMPDIR".into(), "/run/t".into()));
            p.into_iter()
        };
        for paths in [
            Paths::with_root(Path::new("/r")),
            Paths::from_vars(None, Some("/home/u".into()), 501).unwrap(),
        ] {
            let env = sorted(daemon_env(parent(), &paths));
            assert!(env.contains(&"TMUX_TMPDIR=/run/t".to_string()), "{env:?}");
        }
    }

    /// Where the zone database is (NixOS sets it), so the daemon finds zones by name.
    #[test]
    fn daemon_env_passes_tzdir() {
        let parent = || {
            let mut p = parent();
            p.push(("TZDIR".into(), "/etc/zoneinfo".into()));
            p.into_iter()
        };
        for paths in [
            Paths::with_root(Path::new("/r")),
            Paths::from_vars(None, Some("/home/u".into()), 501).unwrap(),
        ] {
            let env = sorted(daemon_env(parent(), &paths));
            assert!(env.contains(&"TZDIR=/etc/zoneinfo".to_string()), "{env:?}");
        }
    }

    /// A daemon that answers `hello` (with `pid`), reads `then_read` more lines, sends
    /// `reply` if given, and hangs up.
    struct Fake {
        _dir: tempfile::TempDir,
        opts: ClientOptions,
    }

    fn fake(then_read: usize) -> Fake {
        fake_with(then_read, dead_pid(), None)
    }

    /// The pid of a process that has exited (and been reaped).
    fn dead_pid() -> u32 {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        pid
    }

    fn fake_with(then_read: usize, pid: u32, reply: Option<String>) -> Fake {
        let dir = tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap();
        let paths = Paths::with_root(dir.path());
        ensure_private_dir(&paths.run_dir()).unwrap();
        let listener = UnixListener::bind(paths.socket("default").unwrap()).unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut framed = Framed::new(stream, LinesCodec::new());
            let line = framed.next().await.unwrap().unwrap();
            let Ok(Incoming::Request { id, .. }) = moa_proto::decode_incoming(&line) else {
                panic!("not a request: {line}");
            };
            let ok = HelloOk {
                brain: "default".into(),
                build: "b".into(),
                rev: 0,
                matched: true,
                pid,
                exe: None,
            };
            framed.send(encode_result(&id, &ok)).await.unwrap();
            for _ in 0..then_read {
                framed.next().await;
            }
            if let Some(reply) = reply {
                framed.send(reply).await.unwrap();
            }
        });
        let opts = ClientOptions {
            paths,
            brain: BrainName::default_brain(),
            client: "test",
            caller: CallerInfo::default(),
            autostart: None,
            on_mismatch: OnMismatch::Accept,
            build: "b".into(),
            upgrade_wait: UPGRADE_WAIT,
        };
        Fake { _dir: dir, opts }
    }

    /// `moa switch`'s wait for a daemon the service manager starts: answered once a socket
    /// is there; nothing answering within the limit is "not running", and nothing is started.
    #[tokio::test]
    async fn a_daemon_another_starter_brings_up_is_waited_for() {
        let f = fake(0);
        let client = Client::connect_started(f.opts.clone(), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(client.hello().brain, "default");

        let dir = tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap();
        let paths = Paths::with_root(dir.path());
        ensure_private_dir(&paths.run_dir()).unwrap();
        let opts = ClientOptions {
            paths: paths.clone(),
            ..f.opts.clone()
        };
        let started = std::time::Instant::now();
        let err = Client::connect_started(opts, Duration::from_millis(200))
            .await
            .err()
            .expect("nothing answers");
        assert!(matches!(err, ClientError::NotRunning(_)), "{err}");
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert!(!paths.socket("default").unwrap().exists());
    }

    #[tokio::test]
    async fn a_reply_that_never_comes_is_stopped() {
        let f = fake(1);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let err = client.call(Op::SessionLs { all: false }).await.unwrap_err();
        assert!(matches!(err, ClientError::Stopped { .. }), "{err}");
        assert_eq!(err.to_string(), "moa stopped before answering; try again");
    }

    #[tokio::test]
    async fn a_write_that_got_no_reply_may_have_been_saved() {
        let f = fake(1);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let op = Op::NoteAdd {
            text: "n".into(),
            project: None,
            kind: None,
        };
        assert!(op.writes());
        let err = client.call(op).await.unwrap_err();
        assert!(matches!(err, ClientError::Stopped { wrote: true }), "{err}");
        assert_eq!(
            err.to_string(),
            "moa stopped before answering; it may have saved that, so check before trying again"
        );
    }

    #[tokio::test]
    async fn status_and_subscribe_also_say_stopped() {
        let f = fake(1);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let err = client.status().await.unwrap_err();
        assert!(matches!(err, ClientError::Stopped { .. }), "{err}");
        let f = fake(1);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let err = client.subscribe(&[Topic::Sessions]).await.unwrap_err();
        assert!(matches!(err, ClientError::Stopped { .. }), "{err}");
    }

    #[tokio::test]
    async fn the_end_of_the_connection_with_nothing_awaited_is_closed() {
        let f = fake(0);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let err = client.next_notice().await.unwrap_err();
        assert!(matches!(err, ClientError::Closed), "{err}");
        assert_eq!(err.to_string(), "moa closed the connection");
    }

    #[tokio::test]
    async fn shutdown_ending_the_connection_with_the_process_gone_is_ok() {
        let f = fake(1);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn shutdown_fails_when_the_process_stays_alive() {
        // This test process is alive for as long as the test runs.
        let f = fake_with(1, std::process::id(), None);
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let err = client
            .shutdown_within(Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(matches!(err, ClientError::Io(_)), "{err}");
        assert_eq!(err.to_string(), "moa didn't stop within 10 s");
    }

    #[tokio::test]
    async fn shutdown_fails_when_the_daemon_answers_with_an_error() {
        let refusal = moa_proto::encode_error(
            Some(&Id::Num(2)),
            &RpcError {
                code: code::FAILED,
                message: "no, not now".into(),
            },
        );
        let f = fake_with(1, dead_pid(), Some(refusal));
        let mut client = Client::connect(f.opts.clone()).await.unwrap();
        let err = client.shutdown().await.unwrap_err();
        assert!(matches!(err, ClientError::Rpc(_)), "{err}");
        assert_eq!(err.to_string(), "no, not now");
    }

    /// A root with a socket listening for the default brain, and options for it.
    fn listening() -> (tempfile::TempDir, ClientOptions, UnixListener) {
        let dir = tempfile::Builder::new()
            .prefix("moa")
            .tempdir_in("/tmp")
            .unwrap();
        let paths = Paths::with_root(dir.path());
        ensure_private_dir(&paths.run_dir()).unwrap();
        let listener = UnixListener::bind(paths.socket("default").unwrap()).unwrap();
        let opts = ClientOptions {
            paths,
            brain: BrainName::default_brain(),
            client: "test",
            caller: CallerInfo::default(),
            autostart: None,
            on_mismatch: OnMismatch::Accept,
            build: "b".into(),
            upgrade_wait: UPGRADE_WAIT,
        };
        (dir, opts, listener)
    }

    type Conn = Framed<tokio::net::UnixStream, LinesCodec>;

    /// The next connection, its `hello` answered as process `pid` on build `build`.
    async fn greeted(listener: &UnixListener, pid: u32, build: &str) -> Conn {
        let (stream, _) = listener.accept().await.unwrap();
        let mut conn = Framed::new(stream, LinesCodec::new());
        let (id, method, _) = request(&mut conn).await.expect("a hello");
        assert_eq!(method, "hello");
        let ok = HelloOk {
            brain: "default".into(),
            build: build.into(),
            rev: 0,
            matched: true,
            pid,
            exe: None,
        };
        conn.send(encode_result(&id, &ok)).await.unwrap();
        conn
    }

    /// The next request's id, method and params, read as a daemon of any build would.
    async fn request(conn: &mut Conn) -> Option<(Id, String, Value)> {
        let line = conn.next().await?.unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        let id = serde_json::from_value(v["id"].clone()).unwrap();
        let method = v["method"].as_str().unwrap().to_string();
        Some((id, method, v.get("params").cloned().unwrap_or(Value::Null)))
    }

    /// A daemon from before live updates: `upgrade`'s params are `NoParams`, which refuses a
    /// field it doesn't know (`INVALID_PARAMS`) and takes `{}` as a stop. Each upgrade's
    /// params and how they were taken go to `seen`.
    async fn old_daemon(listener: UnixListener, seen: mpsc::UnboundedSender<(Value, bool)>) {
        let mut conn = greeted(&listener, std::process::id(), "old").await;
        while let Some((id, method, params)) = request(&mut conn).await {
            assert_eq!(method, "upgrade");
            let taken = serde_json::from_value::<moa_core::op::NoParams>(params.clone()).is_ok();
            seen.send((params, taken)).unwrap();
            if !taken {
                let e = RpcError {
                    code: code::INVALID_PARAMS,
                    message: "the parameters for upgrade don't fit".into(),
                };
                conn.send(moa_proto::encode_error(Some(&id), &e))
                    .await
                    .unwrap();
                continue;
            }
            conn.send(encode_result(&id, &json!({}))).await.unwrap();
            return;
        }
    }

    /// Important 1: an old daemon refuses `if_stale` and still runs; it takes the bare
    /// `upgrade` (`{}`) as a stop. Both read as `None`.
    #[tokio::test]
    async fn an_old_daemon_reads_as_none_both_ways() {
        let (_dir, opts, listener) = listening();
        let (seen_tx, mut seen) = mpsc::unbounded_channel();
        tokio::spawn(old_daemon(listener, seen_tx));
        let mut client = Client::connect(opts).await.unwrap();

        assert!(client.ask_upgrade(true).await.unwrap().is_none());
        assert_eq!(
            seen.recv().await.unwrap(),
            (json!({"if_stale": true}), false),
            "refused: it still runs"
        );
        assert!(client.ask_upgrade(false).await.unwrap().is_none());
        assert_eq!(
            seen.recv().await.unwrap(),
            (json!({}), true),
            "a bare upgrade: it stops"
        );
    }

    /// A daemon that answers `upgrade` with `reply`, then keeps the connection open: its
    /// upgrade never finishes.
    async fn stuck_daemon(listener: UnixListener, reply: Value) {
        stuck_daemon_asking(listener, reply, None).await
    }

    /// [`stuck_daemon`], whose `status` says a question has waited since `since`.
    async fn stuck_daemon_asking(listener: UnixListener, reply: Value, since: Option<&str>) {
        let mut conn = greeted(&listener, std::process::id(), "b").await;
        let (id, _, _) = request(&mut conn).await.unwrap();
        conn.send(encode_result(&id, &reply)).await.unwrap();
        while let Some((id, method, _)) = request(&mut conn).await {
            if method == "status" {
                let status = json!({
                    "brain": "default", "build": "b", "pid": 1, "launches": 1,
                    "sessions": {}, "caller": "you", "asking_since": since,
                });
                conn.send(encode_result(&id, &status)).await.unwrap();
            }
        }
    }

    /// Only a reply with no `upgrading` (or a refusal of the params) is a daemon from before
    /// live updates: any other reply this client can't read is an error, not a stop.
    #[tokio::test]
    async fn an_unreadable_upgrade_reply_is_an_error() {
        for reply in [json!({"upgrading": "yes"}), json!("upgrading")] {
            let (_dir, opts, listener) = listening();
            tokio::spawn(stuck_daemon(listener, reply.clone()));
            let mut client = Client::connect(opts).await.unwrap();
            let err = match client.ask_upgrade(true).await {
                Err(e) => e,
                Ok(got) => panic!("{reply} read as {got:?}"),
            };
            assert!(err.to_string().contains("can't read"), "{err}");
        }
    }

    /// Only an upgrade that waits for moa's turn says moa is finishing a turn; one that
    /// doesn't finish otherwise says so plainly.
    #[tokio::test]
    async fn still_in_turn_only_while_moa_is_in_a_turn() {
        for waiting in [true, false] {
            let (_dir, opts, listener) = listening();
            let reply = json!({"upgrading": true, "waiting_for_moa": waiting});
            tokio::spawn(stuck_daemon(listener, reply));
            let mut client = Client::connect(opts).await.unwrap();
            let ok = client.ask_upgrade(false).await.unwrap().unwrap();
            assert_eq!(ok.waiting_for_moa, waiting);
            let limit = Duration::from_millis(200);
            let err = match client.await_upgrade(waiting, limit).await {
                Err(e) => e,
                Ok(_) => panic!("it never finished"),
            };
            match waiting {
                true => assert!(matches!(err, ClientError::StillInTurn), "{err}"),
                false => assert!(matches!(err, ClientError::UpgradeUnfinished(_)), "{err}"),
            }
        }
    }

    /// An upgrade that waits behind a question says so, with since when, and where to answer
    /// it; the limit running out is otherwise the same as ever.
    #[tokio::test]
    async fn a_question_in_moas_turn_is_named() {
        let (_dir, opts, listener) = listening();
        let reply = json!({"upgrading": true, "waiting_for_moa": true});
        tokio::spawn(stuck_daemon_asking(
            listener,
            reply,
            Some("Sun 15 Nov 12:00"),
        ));
        let mut client = Client::connect(opts).await.unwrap();
        let ok = client.ask_upgrade(false).await.unwrap().unwrap();
        let limit = Duration::from_millis(200);
        let err = match client.await_upgrade(ok.waiting_for_moa, limit).await {
            Err(e) => e,
            Ok(_) => panic!("it never finished"),
        };
        assert!(matches!(err, ClientError::StillAsking { .. }), "{err}");
        assert_eq!(
            err.to_string(),
            "a question is waiting for you since Sun 15 Nov 12:00; answer it in moa's window, \
             and moa upgrades right after. Try again in a moment."
        );
    }

    /// A daemon that answers `upgrade` as upgrading, hangs up, and then: with `next`, comes
    /// back as process `next` on build `new`; without, is gone (its next build didn't start).
    async fn upgrading_daemon(listener: UnixListener, pid: u32, next: Option<u32>) {
        let mut conn = greeted(&listener, pid, "old").await;
        let (id, _, _) = request(&mut conn).await.unwrap();
        let reply = json!({"upgrading": true, "waiting_for_moa": false});
        conn.send(encode_result(&id, &reply)).await.unwrap();
        drop(conn);
        match next {
            Some(next) => {
                let mut conn = greeted(&listener, next, "new").await;
                while request(&mut conn).await.is_some() {}
            }
            None => drop(listener),
        }
    }

    async fn upgraded(pid: u32, next: Option<u32>) -> Result<Upgraded, ClientError> {
        let (_dir, opts, listener) = listening();
        tokio::spawn(upgrading_daemon(listener, pid, next));
        let mut client = Client::connect(opts).await.unwrap();
        assert!(client.ask_upgrade(false).await.unwrap().unwrap().upgrading);
        client.await_upgrade(false, Duration::from_secs(1)).await
    }

    /// M2: the same pid on the new build is an upgrade in place; another pid is a restart;
    /// nobody answering is a daemon that stopped while upgrading.
    #[tokio::test]
    async fn the_next_image_is_told_apart() {
        let me = std::process::id();
        match upgraded(me, Some(me)).await {
            Ok(Upgraded::InPlace(c)) => assert_eq!(c.hello().build, "new"),
            Ok(Upgraded::Restarted(_)) => panic!("the same pid restarted"),
            Err(e) => panic!("{e}"),
        }
        match upgraded(me, Some(dead_pid())).await {
            Ok(Upgraded::Restarted(c)) => assert_eq!(c.hello().build, "new"),
            Ok(Upgraded::InPlace(_)) => panic!("another pid upgraded in place"),
            Err(e) => panic!("{e}"),
        }
        match upgraded(me, None).await {
            Err(e @ ClientError::UpgradeStopped) => assert_eq!(
                e.to_string(),
                "moa stopped while upgrading; run the command again to start it"
            ),
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("nobody answered"),
        }
    }

    /// A daemon that refuses its first `status` as stopping, then answers the next
    /// connection as process `next`.
    async fn stopping_daemon(listener: UnixListener, pid: u32, next: u32) {
        let mut conn = greeted(&listener, pid, "old").await;
        let (id, _, _) = request(&mut conn).await.unwrap();
        let e = RpcError {
            code: code::STOPPING,
            message: "moa is stopping; try again".into(),
        };
        conn.send(moa_proto::encode_error(Some(&id), &e))
            .await
            .unwrap();
        drop(conn);
        let mut conn = greeted(&listener, next, "new").await;
        while let Some((id, method, _)) = request(&mut conn).await {
            assert_eq!(method, "status");
            let ok = json!({"brain": "default", "build": "new", "pid": next, "launches": 0,
                "sessions": {}, "caller": "you"});
            conn.send(encode_result(&id, &ok)).await.unwrap();
        }
    }

    /// A call the daemon refused as stopping goes again once the same process answers (it
    /// upgraded in place); another process's answer leaves the refusal as it was.
    #[tokio::test]
    async fn a_stopping_refusal_is_sent_again_only_to_the_same_process() {
        let me = std::process::id();
        for (next, again) in [(me, true), (dead_pid(), false)] {
            let (_dir, opts, listener) = listening();
            tokio::spawn(stopping_daemon(listener, me, next));
            let mut client = Client::connect(opts).await.unwrap();
            match (client.status().await, again) {
                (Ok(s), true) => assert_eq!(s.build, "new"),
                (Err(ClientError::Rpc(e)), false) => assert_eq!(e.code, code::STOPPING),
                (got, _) => panic!("{:?}", got.map(|s| s.pid)),
            }
        }
    }

    #[tokio::test]
    async fn waiting_for_an_exit_sees_a_gone_pid_and_a_live_one() {
        assert!(wait_for_exit(dead_pid(), Duration::from_millis(200)).await);
        assert!(!wait_for_exit(std::process::id(), Duration::from_millis(200)).await);
    }

    /// The old image closing its listener with this connect still in its backlog resets it
    /// (`ECONNRESET`): a daemon that stopped while upgrading, as nothing listening is, never
    /// a raw "Connection reset by peer".
    #[test]
    fn a_connect_the_old_image_dropped_is_a_stopped_upgrade() {
        use io::ErrorKind::{
            BrokenPipe, ConnectionAborted, ConnectionRefused, ConnectionReset, NotFound,
            UnexpectedEof,
        };
        for kind in [
            NotFound,
            ConnectionRefused,
            ConnectionReset,
            ConnectionAborted,
            BrokenPipe,
            UnexpectedEof,
        ] {
            let e = upgrade_error(io::Error::from(kind));
            assert!(matches!(e, ClientError::UpgradeStopped), "{kind:?}: {e}");
        }
        let e = upgrade_error(io::Error::from(io::ErrorKind::PermissionDenied));
        assert!(matches!(e, ClientError::Io(_)), "{e}");
    }
}
