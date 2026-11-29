//! Import from a spike brain (the prototype's SQLite DB) into a v1 store.
//!
//! The spike DB is never changed: it is opened read-only and copied with `VACUUM INTO`, and
//! the copy is what gets read. Everything is written in one transaction of the target store.
//! Reports carry no record contents (see [`report`]).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::tz::TimeZone;
use moa_core::UtcMs;
use moa_core::model::{SessionId, TranscriptCheck};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use sha2::{Digest, Sha256};

use crate::accounts::{AccountMap, ResolvedAccount};
use crate::{Store, StoreError};

mod linked;
mod live;
pub mod report;
pub mod rules;
mod sessions;
mod simple;

pub use report::{ImportReport, Level, RecordNote, TableCounts};

/// How new session ids are made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IdSource {
    /// A uuid v7 that depends only on the brain, the conversation id and its start time, so
    /// every import of the same brain gives the same ids and ids sort by start time.
    Derived,
    /// `00000000-0000-7000-8000-{k:012x}` for k = n, n + 1, ... in import order.
    Sequential(u64),
}

impl IdSource {
    pub fn generator(self) -> IdGen {
        IdGen {
            source: self,
            next: match self {
                IdSource::Derived => 0,
                IdSource::Sequential(n) => n,
            },
        }
    }
}

/// Hands out session ids in import order.
#[derive(Debug)]
pub struct IdGen {
    source: IdSource,
    next: u64,
}

impl IdGen {
    pub fn next_id(&mut self, brain: &str, conversation_id: &str, created_at: UtcMs) -> SessionId {
        match self.source {
            IdSource::Derived => {
                let mut h = Sha256::new();
                h.update(brain.as_bytes());
                h.update([0u8]);
                h.update(conversation_id.as_bytes());
                let digest = h.finalize();
                let mut rand = [0u8; 10];
                rand.copy_from_slice(&digest[..10]);
                let ms = created_at.0.max(0) as u64;
                SessionId(uuid::Builder::from_unix_timestamp_millis(ms, &rand).into_uuid())
            }
            IdSource::Sequential(_) => {
                let k = self.next;
                self.next += 1;
                let base: u128 = 0x0000_0000_0000_7000_8000_0000_0000_0000;
                SessionId(uuid::Uuid::from_u128(
                    base | u128::from(k & 0xffff_ffff_ffff),
                ))
            }
        }
    }
}

/// Everything an import needs to know about the world.
pub struct ImportEnv {
    pub tz: TimeZone,
    /// How the user named `tz` when it has no IANA name (a POSIX string). It is only
    /// recorded, so `export-spike` can read the spike's times in the same zone.
    pub tz_spec: Option<String>,
    pub now: UtcMs,
    /// Names the brain, so derived session ids differ between brains.
    pub brain: String,
    pub accounts: AccountMap,
    pub ids: IdSource,
    pub transcript: fn(&Path, &str) -> TranscriptCheck,
}

#[derive(Debug)]
pub enum ImportError {
    SpikeMissing(PathBuf),
    NotEmpty,
    Store(StoreError),
    Sqlite(rusqlite::Error),
    Io(io::Error),
    /// The spike DB was opened and written while it was read, so the read can't be trusted.
    Changed,
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SpikeMissing(p) => {
                write!(
                    f,
                    "there is no spike database at {}",
                    crate::file_name_of(p)
                )
            }
            Self::NotEmpty => f.write_str("this brain already has projects, sessions or tasks"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Sqlite(e) => write!(f, "the database failed: {e}"),
            Self::Io(e) => write!(f, "a file could not be used: {e}"),
            Self::Changed => {
                f.write_str("the spike's brain changed while it was read; run it again")
            }
        }
    }
}

impl std::error::Error for ImportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SpikeMissing(_) | Self::NotEmpty | Self::Changed => None,
            Self::Store(e) => Some(e),
            Self::Sqlite(e) => Some(e),
            Self::Io(e) => Some(e),
        }
    }
}

impl From<StoreError> for ImportError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<rusqlite::Error> for ImportError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}
impl From<io::Error> for ImportError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Opens a spike DB read-only, waiting up to 5 s for a writer.
///
/// Opened this way, a WAL database with no `-wal` and `-shm` beside it gets both, and they
/// stay: read a spike's own DB through [`read_spike`] instead, which leaves no file behind.
pub fn open_spike_read_only(path: &Path) -> Result<Connection, ImportError> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    Ok(conn)
}

/// Runs `read` on the spike DB at `path`, opened read-only, and leaves no file beside it.
///
/// With a `-wal` there (a connection has the DB open, or one ended without cleaning up) it is
/// a plain read-only open, which makes nothing new. With no `-wal` and no `-journal`, no
/// connection has it open and the main file holds every commit, so it is opened `immutable`
/// (no locks, no `-shm` or `-wal` made). A spike that opens the DB meanwhile could checkpoint
/// under that read and tear it, and it would leave a `-wal`: then the result is thrown away
/// and the DB read once more, the same way. When that read can't be trusted either, it is
/// [`ImportError::Changed`]. `read` is told which attempt it is (0, then 1).
pub fn read_spike<T>(
    path: &Path,
    read: impl FnMut(&Connection, usize) -> Result<T, ImportError>,
) -> Result<T, ImportError> {
    read_spike_with(path, read, |wal| wal.symlink_metadata().is_ok())
}

/// [`read_spike`], with how to tell that a `-wal` is there given (a seam for tests).
fn read_spike_with<T>(
    path: &Path,
    mut read: impl FnMut(&Connection, usize) -> Result<T, ImportError>,
    wal_there: impl Fn(&Path) -> bool,
) -> Result<T, ImportError> {
    let [wal, _, journal] = crate::sidecars(path);
    for attempt in 0..2 {
        if wal_there(&wal) || journal.symlink_metadata().is_ok() || !path.is_file() {
            let conn = open_spike_read_only(path)?;
            return read(&conn, attempt);
        }
        let conn = Connection::open_with_flags(
            immutable_uri(path),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )?;
        let out = read(&conn, attempt);
        drop(conn);
        if !wal_there(&wal) {
            return out;
        }
    }
    Err(ImportError::Changed)
}

/// `file:<path>?mode=ro&immutable=1`, with the bytes a URI gives meaning to escaped.
fn immutable_uri(path: &Path) -> String {
    let mut uri = String::from("file:");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii() && !matches!(b, b'%' | b'?' | b'#') {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    uri
}

/// Copies the spike DB to `dest` with `VACUUM INTO`, through [`read_spike`], and checks the
/// copy (`PRAGMA quick_check`): a copy that fails it is [`ImportError::Changed`]. The spike
/// DB is never created or changed: a missing one is `SpikeMissing`. Rows that live only in
/// its `-wal` are copied.
pub fn snapshot_spike(src: &Path, dest: &Path) -> Result<(), ImportError> {
    if !src.exists() {
        return Err(ImportError::SpikeMissing(src.to_path_buf()));
    }
    read_spike(src, |conn, attempt| {
        if attempt > 0 {
            // The first attempt's copy, thrown away.
            for p in std::iter::once(dest.to_path_buf()).chain(crate::sidecars(dest)) {
                let _ = std::fs::remove_file(p);
            }
        }
        crate::backup::vacuum_into(conn, dest)?;
        Ok(())
    })?;
    let copy = open_spike_read_only(dest)?;
    let check: String = copy.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(ImportError::Changed);
    }
    Ok(())
}

/// One row of a spike table, read by column name.
pub(crate) struct SrcRow {
    cols: &'static [&'static str],
    vals: Vec<Value>,
    /// Some text value was not valid UTF-8 and was read with replacement characters.
    lossy: bool,
}

impl SrcRow {
    fn get(&self, col: &str) -> &Value {
        self.cols
            .iter()
            .position(|c| *c == col)
            .map_or(&Value::Null, |i| &self.vals[i])
    }

    /// The column as text. Numbers are shown as text, a NULL or missing column is `None`.
    pub(crate) fn text(&self, col: &str) -> Option<String> {
        match self.get(col) {
            Value::Null => None,
            Value::Integer(i) => Some(i.to_string()),
            Value::Real(r) => Some(r.to_string()),
            Value::Text(t) => Some(t.clone()),
            Value::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
        }
    }

    /// [`SrcRow::text`] without copying a text value.
    pub(crate) fn text_cow(&self, col: &str) -> Option<Cow<'_, str>> {
        match self.get(col) {
            Value::Text(t) => Some(Cow::Borrowed(t)),
            Value::Blob(b) => Some(String::from_utf8_lossy(b)),
            _ => self.text(col).map(Cow::Owned),
        }
    }

    /// True when a text value of this row was not valid UTF-8 (see [`Src::rows`]).
    pub(crate) fn lossy(&self) -> bool {
        self.lossy
    }

    /// A reference column holding something other than NULL or a whole number: it can't
    /// point at anything.
    pub(crate) fn int_is_bad(&self, col: &str) -> bool {
        !matches!(self.get(col), Value::Null) && self.int(col).is_none()
    }

    pub(crate) fn int(&self, col: &str) -> Option<i64> {
        match self.get(col) {
            Value::Integer(i) => Some(*i),
            Value::Text(t) => t.trim().parse().ok(),
            Value::Real(r) if r.fract() == 0.0 && r.abs() < 9.0e15 => Some(*r as i64),
            _ => None,
        }
    }
}

/// The read-only snapshot of the spike DB. A table or column an older spike DB lacks reads
/// as empty or NULL (G6).
pub(crate) struct Src<'a> {
    pub(crate) conn: &'a Connection,
}

impl Src<'_> {
    fn columns(&self, table: &str) -> Result<HashSet<String>, ImportError> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            [table],
            |r| r.get(0),
        )?;
        if !exists {
            return Ok(HashSet::new());
        }
        let mut stmt = self
            .conn
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
        let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
        Ok(names.collect::<Result<_, _>>()?)
    }

    /// Reads `cols` of `table` ordered by `order`, only the rows `filter` keeps when it is
    /// given. `filter` is a WHERE clause written in code, never built from data. `rowid` is
    /// always available.
    pub(crate) fn rows(
        &self,
        table: &str,
        cols: &'static [&'static str],
        filter: Option<&str>,
        order: &str,
    ) -> Result<Vec<SrcRow>, ImportError> {
        let have = self.columns(table)?;
        if have.is_empty() {
            return Ok(Vec::new());
        }
        let select: Vec<String> = cols
            .iter()
            .map(|c| {
                if *c == "rowid" || have.contains(*c) {
                    format!("\"{c}\"")
                } else {
                    format!("NULL AS \"{c}\"")
                }
            })
            .collect();
        let filter = filter.map(|f| format!(" WHERE {f}")).unwrap_or_default();
        let sql = format!(
            "SELECT {} FROM \"{table}\"{filter} ORDER BY {order}",
            select.join(", ")
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            // Read by reference so that text which isn't valid UTF-8 can't fail the import:
            // text and blobs are both read as text, with replacement characters if needed.
            let mut lossy = false;
            let mut vals = Vec::with_capacity(cols.len());
            for i in 0..cols.len() {
                vals.push(match r.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => Value::Integer(n),
                    ValueRef::Real(f) => Value::Real(f),
                    ValueRef::Text(b) | ValueRef::Blob(b) => match std::str::from_utf8(b) {
                        Ok(t) => Value::Text(t.to_string()),
                        Err(_) => {
                            lossy = true;
                            Value::Text(String::from_utf8_lossy(b).into_owned())
                        }
                    },
                });
            }
            Ok(SrcRow { cols, vals, lossy })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// The state shared by the table importers of one import.
pub(crate) struct Run<'a> {
    pub(crate) env: &'a ImportEnv,
    pub(crate) src: Src<'a>,
    pub(crate) notes: Vec<RecordNote>,
    pub(crate) tables: Vec<TableCounts>,
    pub(crate) setup_skipped: Vec<String>,
    pub(crate) project_ids: HashSet<i64>,
    /// Spike conversation id to the session id it was given.
    pub(crate) session_ids: HashMap<String, SessionId>,
    resolved: HashMap<String, ResolvedAccount>,
    dirty: bool,
}

impl Run<'_> {
    /// Resolves a spike account string, once per distinct string (it looks at the disk), and
    /// gives the account its report number.
    pub(crate) fn resolve_account(&mut self, raw: &str) -> ResolvedAccount {
        let env = self.env;
        let a = self
            .resolved
            .entry(raw.to_string())
            .or_insert_with(|| env.accounts.resolve(raw))
            .clone();
        env.accounts.index_of(&a.name);
        a
    }

    pub(crate) fn warn(&mut self, table: &'static str, key: &str, reason: &'static str) {
        self.dirty = true;
        self.notes.push(RecordNote {
            table,
            key: key.to_string(),
            level: Level::Warn,
            reason,
        });
    }

    pub(crate) fn info(&mut self, table: &'static str, key: &str, reason: &'static str) {
        self.notes.push(RecordNote {
            table,
            key: key.to_string(),
            level: Level::Info,
            reason,
        });
    }

    /// Warns when a text value of the record was not valid UTF-8. The generic reason is used
    /// because the importers read many columns at once and the reading layer doesn't name them.
    pub(crate) fn check_text(&mut self, table: &'static str, key: &str, row: &SrcRow) {
        if row.lossy() {
            self.warn(table, key, report::R_TEXT_LOSSY);
        }
    }

    /// G4 for a project reference: NULL is none; a value that isn't a whole number or names
    /// no project is none with `reason`.
    pub(crate) fn project_ref(
        &mut self,
        table: &'static str,
        key: &str,
        row: &SrcRow,
        reason: &'static str,
    ) -> Option<i64> {
        if row.int_is_bad("project_id") {
            self.warn(table, key, reason);
            return None;
        }
        let ids = &self.project_ids;
        let ruled = rules::reference(row.int("project_id"), |p| ids.contains(&p), reason);
        self.rule(table, key, ruled)
    }

    /// Takes the value of a rule and warns if the rule had a reason.
    pub(crate) fn rule<T>(&mut self, table: &'static str, key: &str, ruled: rules::Ruled<T>) -> T {
        if let Some(reason) = ruled.1 {
            self.warn(table, key, reason);
        }
        ruled.0
    }

    /// Ends a record: 1 if it got any warning since the last call, else 0.
    pub(crate) fn end_record(&mut self) -> usize {
        std::mem::take(&mut self.dirty) as usize
    }

    pub(crate) fn finish(
        &mut self,
        table: &'static str,
        source: usize,
        imported: usize,
        warned: usize,
    ) {
        self.tables.push(TableCounts {
            table,
            source,
            imported,
            warned,
        });
    }
}

/// `#<id>`: how a report names a record that has an integer id.
pub(crate) fn id_key(id: i64) -> String {
    format!("#{id}")
}

/// The first 8 characters of a spike conversation id: how a report names a session.
pub(crate) fn conversation_key(id: &str) -> String {
    id.chars().take(8).collect()
}

/// The zone the import read the spike's times in, for `meta.spike_import`: its IANA name if
/// it has one, else the POSIX string it was given, else `None` (a zone with neither can't be
/// written down, and a later export then falls back to the system zone).
fn zone_label(env: &ImportEnv) -> Option<String> {
    env.tz
        .iana_name()
        .map(str::to_owned)
        .or_else(|| env.tz_spec.clone())
}

/// The zone recorded by the import that made this brain, if one was recorded. Its text is an
/// IANA name or a POSIX string, as `TimeZone::get` / `TimeZone::posix` read them.
pub fn recorded_zone(store: &Store) -> Option<String> {
    let json: String = store
        .conn()
        .query_row(
            "SELECT value FROM meta WHERE key = 'spike_import'",
            [],
            |r| r.get(0),
        )
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&json).ok()?;
    v.get("tz")?.as_str().map(str::to_owned)
}

/// Imports the spike brain at `spike_db` into the empty store `dst`, in one transaction.
pub fn import_spike(
    spike_db: &Path,
    dst: &mut Store,
    env: &ImportEnv,
) -> Result<ImportReport, ImportError> {
    let tmp = tempfile::tempdir()?;
    let snapshot = tmp.path().join("spike-snapshot.db");
    snapshot_spike(spike_db, &snapshot)?;
    let conn = open_spike_read_only(&snapshot)?;

    let tx = dst
        .conn_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let occupied: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects) OR EXISTS(SELECT 1 FROM sessions) \
         OR EXISTS(SELECT 1 FROM tasks)",
        [],
        |r| r.get(0),
    )?;
    if occupied {
        return Err(ImportError::NotEmpty);
    }

    let mut run = Run {
        env,
        src: Src { conn: &conn },
        notes: Vec::new(),
        tables: Vec::new(),
        setup_skipped: Vec::new(),
        project_ids: HashSet::new(),
        session_ids: HashMap::new(),
        resolved: HashMap::new(),
        dirty: false,
    };
    simple::projects(&mut run, &tx)?;
    sessions::import(&mut run, &tx)?;
    linked::import(&mut run, &tx)?;
    simple::notes(&mut run, &tx)?;
    simple::groups(&mut run, &tx)?;
    simple::activity(&mut run, &tx)?;
    simple::meta(&mut run, &tx)?;

    let source_name = spike_db
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let summary = serde_json::json!({
        "source_name": source_name,
        "at": env.now.0,
        "tz": zone_label(env),
        "tables": run.tables,
        "setup_skipped": run.setup_skipped,
    });
    tx.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('spike_import', ?1)",
        [summary.to_string()],
    )?;
    tx.commit()?;

    Ok(ImportReport {
        source_name,
        tables: run.tables,
        notes: run.notes,
        accounts: env.accounts.seen_numbered(),
        setup_skipped: run.setup_skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAL-mode DB with one row, closed, so no `-wal` or `-shm` is left beside it.
    fn quiescent_wal_db(dir: &Path) -> PathBuf {
        let db = dir.join("brain.db");
        let c = Connection::open(&db).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        c.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
            .unwrap();
        drop(c);
        db
    }

    fn sidecars_there(db: &Path) -> Vec<PathBuf> {
        crate::sidecars(db)
            .into_iter()
            .filter(|p| p.symlink_metadata().is_ok())
            .collect()
    }

    fn count(conn: &Connection) -> Result<i64, ImportError> {
        Ok(conn.query_row("SELECT count(*) FROM t", [], |r| r.get(0))?)
    }

    #[test]
    fn reading_a_quiescent_spike_db_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = quiescent_wal_db(dir.path());
        assert_eq!(sidecars_there(&db), Vec::<PathBuf>::new());
        assert_eq!(read_spike(&db, |c, _| count(c)).unwrap(), 1);
        assert_eq!(sidecars_there(&db), Vec::<PathBuf>::new());
        let snap = dir.path().join("snap/brain.db");
        snapshot_spike(&db, &snap).unwrap();
        assert_eq!(sidecars_there(&db), Vec::<PathBuf>::new());
        // The plain read-only open is what made them.
        drop(
            open_spike_read_only(&db)
                .unwrap()
                .query_row("SELECT 1", [], |_| Ok(())),
        );
        assert!(!sidecars_there(&db).is_empty());
    }

    /// The `-wal` seen at each check, in turn: before a read, then after it.
    fn wal_answers(answers: &[bool]) -> impl Fn(&Path) -> bool + '_ {
        let next = std::cell::Cell::new(0);
        move |_| {
            let i = next.get();
            next.set(i + 1);
            answers[i]
        }
    }

    #[test]
    fn a_wal_that_appears_during_the_read_means_one_more_read() {
        let dir = tempfile::tempdir().unwrap();
        let db = quiescent_wal_db(dir.path());
        let mut attempts = Vec::new();
        // Before 0: none; after 0: one appeared; before 1: there, so a plain open, trusted.
        let n = read_spike_with(
            &db,
            |c, attempt| {
                attempts.push(attempt);
                count(c)
            },
            wal_answers(&[false, true, true]),
        )
        .unwrap();
        assert_eq!((n, attempts), (1, vec![0, 1]));

        // A `-wal` that comes and goes around both reads: neither can be trusted.
        let mut attempts = Vec::new();
        let r = read_spike_with(
            &db,
            |c, attempt| {
                attempts.push(attempt);
                count(c)
            },
            wal_answers(&[false, true, false, true]),
        );
        assert!(matches!(r, Err(ImportError::Changed)), "{r:?}");
        assert_eq!(attempts, [0, 1]);
        assert_eq!(
            ImportError::Changed.to_string(),
            "the spike's brain changed while it was read; run it again"
        );
    }

    #[test]
    fn a_path_with_uri_characters_opens_immutable() {
        let dir = tempfile::tempdir().unwrap();
        let odd = dir.path().join("a?b#c%d é");
        std::fs::create_dir(&odd).unwrap();
        let db = quiescent_wal_db(&odd);
        assert_eq!(read_spike(&db, |c, _| count(c)).unwrap(), 1);
        assert_eq!(sidecars_there(&db), Vec::<PathBuf>::new());
    }

    #[test]
    fn sequential_ids_count_up_in_order() {
        let mut g = IdSource::Sequential(5).generator();
        let a = g.next_id("b", "c1", UtcMs(0));
        let b = g.next_id("b", "c2", UtcMs(0));
        assert_eq!(a.to_string(), "00000000-0000-7000-8000-000000000005");
        assert_eq!(b.to_string(), "00000000-0000-7000-8000-000000000006");
        let mut g = IdSource::Sequential(0xabc).generator();
        assert_eq!(
            g.next_id("b", "c", UtcMs(0)).to_string(),
            "00000000-0000-7000-8000-000000000abc"
        );
    }

    #[test]
    fn derived_ids_are_stable_v7_and_sort_by_time() {
        let mut g = IdSource::Derived.generator();
        let a = g.next_id("brain", "conv", UtcMs(1_700_000_000_000));
        let again =
            IdSource::Derived
                .generator()
                .next_id("brain", "conv", UtcMs(1_700_000_000_000));
        assert_eq!(a, again);
        assert_eq!(a.0.get_version_num(), 7);
        assert_ne!(a, g.next_id("other", "conv", UtcMs(1_700_000_000_000)));
        assert_ne!(a, g.next_id("brain", "conv2", UtcMs(1_700_000_000_000)));
        let later = g.next_id("brain", "conv", UtcMs(1_700_000_001_000));
        assert!(a.to_string() < later.to_string());
        // Before 1970 the time clamps to zero instead of wrapping.
        let early = g.next_id("brain", "conv", UtcMs(-5));
        assert!(early.to_string().starts_with("00000000-0000-7"));
    }

    #[test]
    fn keys_carry_no_contents() {
        assert_eq!(id_key(7), "#7");
        assert_eq!(conversation_key("3f9a1c52-7d4e"), "3f9a1c52");
        assert_eq!(conversation_key("ab"), "ab");
    }
}
