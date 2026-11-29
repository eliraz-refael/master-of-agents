//! The import -> export comparison: is an export of an imported brain the spike brain it came
//! from? Shared by the round-trip tests (fixtures, generated brains, a local real brain) and
//! `moa switch --dry-run`. It derives what the export should hold from each source row and the
//! import's own rules, never from fixture ids.
//!
//! Its report is contents-free, as the import's is: a difference names a table, a record's
//! key (`#id`, or a session's 8-character prefix) and a column, never a value, a long id, a
//! path or a name.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::path::Path;

use jiff::tz::TimeZone;
use moa_core::time::{parse_date, spike_local_to_utc};
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::accounts::AccountMap;
use crate::import::report::ASK_SWITCHED_REPLY;
use crate::import::rules::group_path;
use crate::import::{Level, RecordNote};

/// How times (and dates) are compared.
#[derive(Clone, Debug)]
pub enum TimeMode {
    /// Equal as text. For fixtures and generated brains, whose times are in the export's format.
    Text,
    /// Both sides parse to the same instant. For real brains, which may use a `T` separator
    /// or fractions.
    Instant(TimeZone),
}

/// What differs about one record.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub enum DiffWhat {
    /// The source has it and the export doesn't.
    Missing,
    /// The export has it and the source doesn't.
    Extra,
    /// This column's value differs.
    Column(String),
    /// The table's columns differ (`key` is empty); its rows aren't compared.
    ColumnNames,
}

/// One difference between a spike brain and its export. `key` is the record's key as the
/// import's report gives it (see [`compare_spike`]).
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Difference {
    pub table: &'static str,
    pub key: String,
    pub what: DiffWhat,
}

/// What [`compare_spike`] found.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct CompareReport {
    /// Records left out because the import warned about them.
    pub excluded: usize,
    pub differences: Vec<Difference>,
}

impl CompareReport {
    /// The report for a person: one line when the export matches, else a line per difference.
    pub fn render_text(&self) -> String {
        let left_out = match self.excluded {
            1 => "1 record the import warned about is left out".to_string(),
            n => format!("{n} records the import warned about are left out"),
        };
        if self.differences.is_empty() {
            return format!("the export matches the spike ({left_out})\n");
        }
        let mut out = format!(
            "the export differs from the spike in {} {} ({left_out}):\n",
            self.differences.len(),
            if self.differences.len() == 1 {
                "place"
            } else {
                "places"
            }
        );
        for d in &self.differences {
            let _ = match &d.what {
                DiffWhat::Missing => {
                    writeln!(out, "  {} {}: missing from the export", d.table, d.key)
                }
                DiffWhat::Extra => writeln!(
                    out,
                    "  {} {}: the export has a record the spike lacks",
                    d.table, d.key
                ),
                DiffWhat::Column(c) => {
                    writeln!(out, "  {} {}: column {c} differs", d.table, d.key)
                }
                DiffWhat::ColumnNames => writeln!(out, "  {}: column names differ", d.table),
            };
        }
        out
    }
}

/// Why a comparison couldn't run. It names the side and the table, never a path or the
/// database's own error text (which can hold one).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompareError {
    /// The spike's brain is missing, isn't a database, or can't be opened.
    OpenSpike,
    /// The export is missing, isn't a database, or can't be opened.
    OpenExport,
    /// A table of the spike's brain couldn't be read.
    ReadSpike { table: &'static str },
    /// A table of the export couldn't be read.
    ReadExport { table: &'static str },
}

impl fmt::Display for CompareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenSpike => f.write_str("couldn't open the spike's brain"),
            Self::OpenExport => f.write_str("couldn't open the export"),
            Self::ReadSpike { table } => write!(f, "couldn't read the spike's brain ({table})"),
            Self::ReadExport { table } => write!(f, "couldn't read the export ({table})"),
        }
    }
}

impl std::error::Error for CompareError {}

type Row = BTreeMap<String, Value>;

/// Which database a read is from, for [`CompareError`].
#[derive(Clone, Copy)]
enum Side {
    Spike,
    Export,
}

impl Side {
    fn read_error(self, table: &'static str) -> CompareError {
        match self {
            Self::Spike => CompareError::ReadSpike { table },
            Self::Export => CompareError::ReadExport { table },
        }
    }
}

/// Opens a database read-only and reads its schema once, so a file that is missing, is a
/// folder or isn't a database fails here, as an open error.
fn open_ro(path: &Path, side: Side) -> Result<(Connection, Side), CompareError> {
    let err = match side {
        Side::Spike => CompareError::OpenSpike,
        Side::Export => CompareError::OpenExport,
    };
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_| err)?;
    c.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })
    .map_err(|_| err)?;
    Ok((c, side))
}

type Db = (Connection, Side);

fn has_table((c, side): &Db, table: &'static str) -> Result<bool, CompareError> {
    c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .map_err(|_| side.read_error(table))
}

/// Every row of a table (empty when an older spike DB lacks it), with `rowid` as `__rowid`.
fn dump(db: &Db, table: &'static str) -> Result<Vec<Row>, CompareError> {
    if !has_table(db, table)? {
        return Ok(Vec::new());
    }
    let (c, side) = db;
    let read = || -> rusqlite::Result<Vec<Row>> {
        let mut stmt = c.prepare(&format!(
            "SELECT rowid AS __rowid, * FROM {table} ORDER BY rowid"
        ))?;
        let cols: Vec<String> = stmt.column_names().map(str::to_string).collect();
        stmt.query_map([], |r| {
            let mut row = Row::new();
            for (i, col) in cols.iter().enumerate() {
                // Real brains hold text that isn't valid UTF-8; read it lossily.
                let v = match r.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => Value::Integer(n),
                    ValueRef::Real(f) => Value::Real(f),
                    ValueRef::Text(b) | ValueRef::Blob(b) => {
                        Value::Text(String::from_utf8_lossy(b).into_owned())
                    }
                };
                row.insert(col.clone(), v);
            }
            Ok(row)
        })?
        .collect()
    };
    read().map_err(|_| side.read_error(table))
}

fn text_of(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::Text(t)) => Some(t),
        _ => None,
    }
}

fn int_of(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Integer(i)) => *i,
        _ => 0,
    }
}

/// A time column as it is compared. Blank is NULL, as the import reads it.
fn time(v: &Value, mode: &TimeMode) -> Value {
    match (v, mode) {
        (Value::Text(t), _) if t.trim().is_empty() && matches!(mode, TimeMode::Instant(_)) => {
            Value::Null
        }
        (Value::Text(t), TimeMode::Instant(tz)) => match spike_local_to_utc(t, tz) {
            Ok(ms) => Value::Integer(ms.0),
            Err(_) => v.clone(),
        },
        _ => v.clone(),
    }
}

fn date(v: &Value, mode: &TimeMode) -> Value {
    match (v, mode) {
        (Value::Text(t), TimeMode::Instant(_)) => {
            if t.trim().is_empty() {
                Value::Null
            } else {
                parse_date(t).map_or_else(|_| v.clone(), |d| Value::Text(d.to_string()))
            }
        }
        _ => v.clone(),
    }
}

/// Suggestion actions compare as lists of word lists, not as text. A line that doesn't split
/// leaves the value to compare as text.
fn actions(v: &Value) -> Value {
    match v {
        Value::Text(raw) if raw.trim().is_empty() => Value::Null,
        Value::Text(raw) => match serde_json::from_str::<Vec<String>>(raw) {
            Ok(lines) => {
                let split: Result<Vec<Vec<String>>, _> =
                    lines.iter().map(|l| shell_words::split(l)).collect();
                match split.ok().and_then(|s| serde_json::to_string(&s).ok()) {
                    Some(s) => Value::Text(s),
                    None => v.clone(),
                }
            }
            Err(_) => v.clone(),
        },
        other => other.clone(),
    }
}

struct Table {
    name: &'static str,
    pk: &'static str,
    times: &'static [&'static str],
    dates: &'static [&'static str],
}

const TABLES: [Table; 8] = [
    Table {
        name: "projects",
        pk: "id",
        times: &["created_at", "updated_at"],
        dates: &["last_activity"],
    },
    Table {
        name: "tasks",
        pk: "id",
        times: &["created_at", "updated_at"],
        dates: &["today", "due"],
    },
    Table {
        name: "notes",
        pk: "id",
        times: &["created_at"],
        dates: &[],
    },
    Table {
        name: "suggestions",
        pk: "id",
        times: &["created_at", "resolved_at"],
        dates: &[],
    },
    Table {
        name: "sessions",
        pk: "session_id",
        times: &["first_seen", "last_seen", "asleep_at"],
        dates: &[],
    },
    Table {
        name: "events",
        pk: "id",
        times: &["ts"],
        dates: &[],
    },
    Table {
        name: "asks",
        pk: "id",
        times: &["ts", "answered_at"],
        dates: &[],
    },
    Table {
        name: "activity",
        pk: "id",
        times: &["ts"],
        dates: &[],
    },
];

/// How a report names a source row: the first 8 characters of a session's id, else `#id`
/// (`#rowid` for tables without an integer id).
fn key(table: &str, row: &Row) -> String {
    match table {
        "sessions" => text_of(row.get("session_id"))
            .unwrap_or_default()
            .chars()
            .take(8)
            .collect(),
        "groups" | "meta" => format!("#{}", int_of(row.get("__rowid"))),
        _ => format!("#{}", int_of(row.get("id"))),
    }
}

/// The spike's own reading of `waiting`: it holds only while the session's newest prompt,
/// stop or waiting event is a waiting event that is not the idle ping.
fn still_waiting(events: &[Row], session: &str) -> bool {
    let newest = events.iter().rfind(|e| {
        text_of(e.get("session_id")) == Some(session)
            && matches!(text_of(e.get("kind")), Some("prompt" | "stop" | "waiting"))
            && !(text_of(e.get("kind")) == Some("waiting")
                && text_of(e.get("text"))
                    .is_some_and(|t| t.to_ascii_lowercase().contains("waiting for your input")))
    });
    newest.is_some_and(|e| text_of(e.get("kind")) == Some("waiting"))
}

/// What the export should hold for a source row: the import's rules applied to it.
fn expected(table: &Table, src: &Row, events: &[Row]) -> Row {
    let mut row = src.clone();
    match table.name {
        "sessions" => {
            let state = text_of(src.get("state")).map(str::to_string);
            if state.as_deref() == Some("waiting")
                && !still_waiting(events, text_of(src.get("session_id")).unwrap_or_default())
            {
                row.insert("state".into(), Value::Text("idle".into()));
            }
            // Import keeps an asleep mark only on an ended session.
            if state.as_deref() != Some("ended") {
                row.insert("asleep_at".into(), Value::Null);
            }
            // The spike reads `tmux` only together with a matching pane, and moactl.py clears
            // `pane` on other sessions when a pane is reused but leaves their `tmux`. So tmux
            // is compared only where the source pane is set; elsewhere the export's is NULL.
            if matches!(src.get("pane"), None | Some(Value::Null)) {
                row.insert("tmux".into(), Value::Null);
            }
        }
        "asks" => match text_of(src.get("status")) {
            Some("pending") => {
                row.insert("status".into(), Value::Text("dropped".into()));
            }
            Some("sent" | "received") => {
                row.insert("status".into(), Value::Text("failed".into()));
                row.insert("reply".into(), Value::Text(ASK_SWITCHED_REPLY.into()));
            }
            _ => {}
        },
        _ => {}
    }
    // The spike writes `''` to unlink a task's session, and reads `''` and NULL alike; the
    // import keeps no link for a blank reference.
    let blank_ref = match table.name {
        "tasks" => Some("session_id"),
        "asks" => Some("from_sid"),
        _ => None,
    };
    if let Some(c) = blank_ref
        && text_of(src.get(c)).is_some_and(|t| t.trim().is_empty())
    {
        row.insert(c.into(), Value::Null);
    }
    row
}

fn json((c, _): &Db, key: &str) -> Option<serde_json::Value> {
    c.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|v| serde_json::from_str(&v).ok())
}

/// Compares the export at `out` with the spike brain at `spike` it came from, every column of
/// every table, by the rules above. A source record that the import warned about (same table
/// and key in `notes`, at [`Level::Warn`]) is left out and counted in `excluded`.
///
/// Records are keyed as the import's report keys them: a session by its id's first 8
/// characters, a group or meta row by `#rowid`, anything else by `#id`. A missing source group
/// is keyed by the record that names it (its `groups` row, or a session whose `grp` it is).
/// The meta keys `cursor`, `console_thread` and `setup_skipped` are keyed by name.
///
/// With `accounts`, a console thread's account that isn't equal on both sides must be an
/// absolute path equal to the store path of the source account; without it, an absolute path
/// is accepted as it stands.
///
/// Both files are opened read-only. A file it can't open or read is a [`CompareError`].
pub fn compare_spike(
    spike: &Path,
    out: &Path,
    notes: &[RecordNote],
    mode: &TimeMode,
    accounts: Option<&AccountMap>,
) -> Result<CompareReport, CompareError> {
    let a = open_ro(spike, Side::Spike)?;
    let b = open_ro(out, Side::Export)?;
    let warned: BTreeSet<(&str, &str)> = notes
        .iter()
        .filter(|n| n.level == Level::Warn)
        .map(|n| (n.table, n.key.as_str()))
        .collect();
    let events = dump(&a, "events")?;
    let mut excluded = 0;
    let mut differences = Vec::new();
    let mut differ = |table: &'static str, key: String, what: DiffWhat| {
        differences.push(Difference { table, key, what });
    };

    for table in &TABLES {
        let src_rows = dump(&a, table.name)?;
        let out_rows = dump(&b, table.name)?;
        if let (Some(s), Some(o)) = (src_rows.first(), out_rows.first()) {
            let names = |r: &Row| -> Vec<String> {
                r.keys().filter(|k| *k != "__rowid").cloned().collect()
            };
            if names(s) != names(o) {
                differ(table.name, String::new(), DiffWhat::ColumnNames);
                continue;
            }
        }
        let pk_of = |r: &Row| format!("{:?}", r.get(table.pk).unwrap_or(&Value::Null));
        let by_pk: BTreeMap<String, &Row> = out_rows.iter().map(|r| (pk_of(r), r)).collect();
        let mut seen = BTreeSet::new();
        let mut skipped_pks = BTreeSet::new();
        for src in &src_rows {
            let pk = pk_of(src);
            let rkey = key(table.name, src);
            if warned.contains(&(table.name, rkey.as_str())) {
                excluded += 1;
                skipped_pks.insert(pk);
                continue;
            }
            seen.insert(pk.clone());
            let want = expected(table, src, &events);
            let Some(got) = by_pk.get(&pk) else {
                differ(table.name, rkey, DiffWhat::Missing);
                continue;
            };
            for (col, g) in got.iter().filter(|(c, _)| *c != "__rowid") {
                let w = want.get(col).cloned().unwrap_or(Value::Null);
                let (w, g) = if table.times.contains(&col.as_str()) {
                    (time(&w, mode), time(g, mode))
                } else if table.dates.contains(&col.as_str()) {
                    (date(&w, mode), date(g, mode))
                } else if table.name == "suggestions" && col == "action" {
                    (actions(&w), actions(g))
                } else {
                    (w, g.clone())
                };
                if w != g {
                    differ(table.name, rkey.clone(), DiffWhat::Column(col.clone()));
                }
            }
        }
        // Nothing is invented. An excluded record may or may not be exported.
        for (pk, row) in &by_pk {
            if !(seen.contains(pk) || skipped_pks.contains(pk)) {
                differ(table.name, key(table.name, row), DiffWhat::Extra);
            }
        }
    }

    // groups: a superset of the normalised source (a session's grp adds its own group).
    let mut want: BTreeMap<String, String> = BTreeMap::new();
    for r in dump(&a, "groups")? {
        if let Some(p) = text_of(r.get("path")) {
            want.entry(group_path(p).0)
                .or_insert_with(|| key("groups", &r));
        }
    }
    for r in dump(&a, "sessions")? {
        if let Some(p) = text_of(r.get("grp")) {
            want.entry(group_path(p).0)
                .or_insert_with(|| key("sessions", &r));
        }
    }
    want.remove("");
    let got: BTreeSet<String> = dump(&b, "groups")?
        .iter()
        .filter_map(|r| text_of(r.get("path")).map(str::to_string))
        .collect();
    for (path, origin) in want {
        if !got.contains(&path) {
            differ("groups", origin, DiffWhat::Missing);
        }
    }

    // meta: the cursor is the newest exported event; the other keys are the same JSON.
    let max_event: Option<i64> = if has_table(&b, "events")? {
        b.0.query_row("SELECT max(id) FROM events", [], |r| r.get(0))
            .map_err(|_| Side::Export.read_error("events"))?
    } else {
        None
    };
    let cursor: Option<String> =
        b.0.query_row("SELECT value FROM meta WHERE key = 'cursor'", [], |r| {
            r.get(0)
        })
        .ok();
    if cursor != max_event.map(|m| m.to_string()) {
        differ("meta", "cursor".into(), DiffWhat::Column("value".into()));
    }
    let src_meta = dump(&a, "meta")?;
    let meta_warned = |k: &str| {
        src_meta.iter().any(|r| {
            text_of(r.get("key")) == Some(k) && warned.contains(&("meta", key("meta", r).as_str()))
        })
    };
    for k in ["console_thread", "setup_skipped"] {
        if meta_warned(k) {
            excluded += 1;
            continue;
        }
        let mut want = json(&a, k);
        let mut got = json(&b, k);
        if k == "setup_skipped" && want == Some(serde_json::json!([])) {
            want = None;
        }
        if k == "console_thread"
            && matches!(mode, TimeMode::Instant(_))
            && want != got
            && let (Some(w), Some(g)) = (want.as_mut(), got.as_mut())
            && w.is_object()
            && g.is_object()
        {
            // A real brain may name the account by name; the export gives its store path.
            let exported = g["account"].as_str().unwrap_or_default().to_string();
            let source = w["account"].as_str().unwrap_or_default().to_string();
            let mut account_ok = Path::new(&exported).is_absolute();
            if let Some(accounts) = accounts {
                let store = accounts.resolve(&source).store;
                account_ok &= store.as_deref() == Some(Path::new(&exported));
            }
            if !account_ok {
                differ("meta", k.into(), DiffWhat::Column("account".into()));
            }
            w["account"] = g["account"].clone();
        }
        if want != got {
            differ("meta", k.into(), DiffWhat::Column("value".into()));
        }
    }
    let allowed = ["cursor", "console_thread", "setup_skipped"];
    for r in dump(&b, "meta")? {
        if let Some(k) = text_of(r.get("key"))
            && !allowed.contains(&k)
        {
            differ("meta", key("meta", &r), DiffWhat::Extra);
        }
    }
    Ok(CompareReport {
        excluded,
        differences,
    })
}
