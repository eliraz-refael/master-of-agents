//! `moa switch --dry-run` (L5): each spike brain imported into a temp folder, its export
//! compared with the spike, the moa.toml the switch would write, and what it would refuse.
//! It changes nothing.
//!
//! Each test copies the repo's spike into a TempBrain root (`HOME` and `MOA_ROOT`), at
//! `<root>/private/master-of-agents/spike`, and never runs it. The spike's brains are
//! Typical fixtures: the default brain in the spike's own folder and `work` under
//! `~/.local/share/moa`. Their accounts are the stores `<root>/.acct-a`, `<root>/.acct-b`
//! and `<root>/.codex`.
//!
//! Every run is hermetic: `PATH` is `<root>/bin` alone (the stable `moa`, its `moactl`, and a
//! `codex` that is never run), and `TMPDIR` is `<root>/tmp`, which must be empty again after
//! each run.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use moa_testkit::brain::TYPICAL_TZ;
use moa_testkit::{Scenario, SpikeFixture, TempBrain, ids};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};

const MOA: &str = env!("CARGO_BIN_EXE_moa");

/// What the dry run says after each brain's comparison, when the export is the spike.
const MATCHES: &str = "the export matches the spike (";
const REFUSE: &str = "the switch would refuse: ";

struct Rig {
    tb: TempBrain,
    spike: PathBuf,
}

/// The repo's spike, which is only ever read.
fn repo_spike() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spike")
}

/// Copies the spike to `to`, without a brain DB, error logs or Python caches.
fn copy_spike(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("brain.db") || name.ends_with(".err") || name == "__pycache__" {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        if entry.file_type().unwrap().is_dir() {
            copy_spike(&src, &dst);
        } else {
            fs::copy(&src, &dst).unwrap();
            let mode = fs::metadata(&src).unwrap().permissions().mode() | 0o600;
            fs::set_permissions(&dst, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
}

fn rig() -> Rig {
    let tb = TempBrain::new(None);
    let root = tb.root().to_path_buf();
    let spike = root.join("private/master-of-agents/spike");
    copy_spike(&repo_spike(), &spike);
    SpikeFixture::write(
        &spike.join("master-chat/brain.db"),
        Scenario::Typical,
        &root,
    )
    .unwrap();
    let work = root.join(".local/share/moa/work/brain.db");
    fs::create_dir_all(work.parent().unwrap()).unwrap();
    SpikeFixture::write(&work, Scenario::Typical, &root).unwrap();
    let rig = Rig { tb, spike };
    rig.env_file("default", "MOA_ACCOUNT=acct-b\nMOA_OPEN_ACCOUNT=acct-b\n");
    rig.env_file("work", "MOA_ACCOUNT=acct-a\n");
    // The fixtures' codex sessions: a store for them.
    fs::create_dir_all(root.join(".codex")).unwrap();
    // The stable v1 `moa`, with its `moactl` beside it.
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(MOA, bin.join("moa")).unwrap();
    symlink(MOA, bin.join("moactl")).unwrap();
    // The codex account's launcher, found on PATH; never run.
    let codex = bin.join("codex");
    fs::write(&codex, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(root.join("tmp")).unwrap();
    rig
}

impl Rig {
    fn root(&self) -> &Path {
        self.tb.root()
    }

    fn env_file(&self, b: &str, text: &str) {
        let p = self.root().join(format!(".config/moa/{b}.env"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn dbs(&self) -> [PathBuf; 2] {
        [
            self.spike.join("master-chat/brain.db"),
            self.root().join(".local/share/moa/work/brain.db"),
        ]
    }

    /// `moa switch --dry-run` with the spike and the stable `moa` given, and `more`.
    fn dry_run(&self, more: &[&str]) -> Output {
        let exe = self.root().join("bin/moa");
        let mut args: Vec<&OsStr> = ["--dry-run", "--exe"].map(OsStr::new).to_vec();
        args.push(exe.as_os_str());
        args.extend(more.iter().map(OsStr::new));
        self.switch(&args)
    }

    /// `moa switch --tz … --spike <the copy> args…`, with the root's environment, `PATH` the
    /// root's `bin` alone and `TMPDIR` the root's `tmp`, which is checked to be empty after.
    fn switch(&self, args: &[&OsStr]) -> Output {
        let o = Command::new(MOA)
            .env_clear()
            .envs(self.tb.env())
            .env("PATH", self.root().join("bin"))
            .env("TMPDIR", self.root().join("tmp"))
            .args(["switch", "--tz", TYPICAL_TZ])
            .arg("--spike")
            .arg(&self.spike)
            .args(args)
            .timeout(std::time::Duration::from_secs(30))
            .output()
            .unwrap();
        let left: Vec<_> = fs::read_dir(self.root().join("tmp")).unwrap().collect();
        assert!(left.is_empty(), "temp files left behind: {left:?}");
        o
    }

    /// What no output without `--names` may hold: any fixture text, an account's name, or a
    /// path of the root's (the exe's folder among them).
    fn assert_hidden(&self, all: &str, more: &[&str]) {
        for token in SpikeFixture::brain(Scenario::Typical).tokens() {
            assert!(!all.contains(&token), "{token:?} in:\n{all}");
        }
        let base = self.root().file_name().unwrap().to_str().unwrap();
        let bin = self.root().join("bin").display().to_string();
        for hidden in ["acct-a", "acct-b", base, &bin, "~/bin"].iter().chain(more) {
            assert!(!all.contains(hidden), "{hidden:?} in:\n{all}");
        }
    }

    /// Every file, folder and link under the root: its kind and, for a file, a hash of its
    /// bytes and its mode; for a link, where it points.
    fn tree(&self) -> BTreeMap<PathBuf, String> {
        fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for e in fs::read_dir(dir).unwrap() {
                let e = e.unwrap();
                let p = e.path();
                let rel = p.strip_prefix(root).unwrap().to_path_buf();
                let meta = fs::symlink_metadata(&p).unwrap();
                let what = if meta.file_type().is_symlink() {
                    format!("link {}", fs::read_link(&p).unwrap().display())
                } else if meta.is_dir() {
                    walk(&p, root, out);
                    format!("dir {:o}", meta.permissions().mode())
                } else {
                    format!(
                        "file {:o} {:x}",
                        meta.permissions().mode(),
                        Sha256::digest(fs::read(&p).unwrap())
                    )
                };
                out.insert(rel, what);
            }
        }
        let mut out = BTreeMap::new();
        walk(self.root(), self.root(), &mut out);
        out
    }
}

/// Every row of every table of a spike DB, opened `immutable` (the fixtures are closed), so
/// the dump itself leaves no `-wal` or `-shm` beside it.
fn dump(db: &Path) -> String {
    assert!(no_sidecars(db), "{} has a sidecar file", db.display());
    let uri = format!("file:{}?mode=ro&immutable=1", db.display());
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    let c = Connection::open_with_flags(uri, flags).unwrap();
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut out = String::new();
    for t in tables {
        let mut stmt = c
            .prepare(&format!("SELECT * FROM \"{t}\" ORDER BY rowid"))
            .unwrap();
        let n = stmt.column_count();
        let rows: Vec<String> = stmt
            .query_map([], |r| {
                let vals: Vec<String> = (0..n)
                    .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                    .collect();
                Ok(vals.join("|"))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        out.push_str(&format!("{t}\n{}\n", rows.join("\n")));
    }
    out
}

/// Whether SQLite keeps no file beside `db`: no `-wal`, `-shm` or `-journal`.
fn no_sidecars(db: &Path) -> bool {
    ["-wal", "-shm", "-journal"].iter().all(|x| {
        let mut p = db.as_os_str().to_owned();
        p.push(x);
        fs::symlink_metadata(PathBuf::from(p)).is_err()
    })
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The part of `text` from `from` up to the next `== ` header, or its end.
fn section<'a>(text: &'a str, from: &str) -> &'a str {
    let start = text
        .find(from)
        .unwrap_or_else(|| panic!("no {from:?} in:\n{text}"));
    let rest = &text[start + from.len()..];
    let end = rest.find("\n== ").map_or(rest.len(), |i| i + 1);
    &rest[..end]
}

#[test]
fn a_dry_run_reports_and_changes_nothing() {
    let r = rig();
    // The tree first: a dump taken before it could hide a file the run leaves.
    let before = r.tree();
    let dumps: Vec<String> = r.dbs().iter().map(|d| dump(d)).collect();

    let o = r.dry_run(&[]);
    let (stdout, stderr) = (out(&o), err(&o));
    assert!(o.status.success(), "{stdout}{stderr}");

    // The report: each brain's per-table counts, then its comparison; then the moa.toml.
    for b in ["default", "work"] {
        let s = section(&stdout, &format!("== the {b} brain ==\n"));
        let counts = s.find("Imported from brain.db").expect(s);
        assert!(s.contains("sessions"), "{s}");
        assert!(s.contains(" imported, "), "{s}");
        let matched = s.find(MATCHES).expect(s);
        assert!(counts < matched, "{s}");
        assert!(
            s.contains("records the import warned about are left out)"),
            "{s}"
        );
    }
    let toml = stdout
        .find("# moa.toml, from the spike's config")
        .expect(&stdout);
    assert!(
        stdout.find("== the work brain ==").unwrap() < toml,
        "{stdout}"
    );
    let toml = &stdout[toml..];
    assert!(toml.contains("account #1"), "{toml}");
    assert!(toml.contains("[brains.work]"), "{toml}");
    assert!(!stdout.contains(REFUSE), "{stdout}");

    // The codex launcher is on PATH, its path hidden; the default brain lists only the
    // accounts it mentions (not the skipped `account #4`).
    assert!(toml.contains("launcher = \"(on PATH, hidden)\""), "{toml}");
    let default = section(&stdout, "== the default brain ==\n");
    assert!(default.contains("  account #3\n"), "{default}");
    assert!(!default.contains("account #4"), "{default}");

    // Contents: no fixture's text, no account's name, no path of the root's; as JSON too.
    r.assert_hidden(&format!("{stdout}{stderr}"), &[]);
    let o = r.dry_run(&["--json"]);
    assert!(o.status.success(), "{}", err(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["refusals"], serde_json::json!([]), "{v}");
    assert_eq!(v["way_back"], serde_json::json!([]), "{v}");
    assert!(
        v["moa_toml"].as_str().unwrap().contains("account #1"),
        "{v}"
    );
    r.assert_hidden(&format!("{}{}", out(&o), err(&o)), &[]);

    // Nothing changed: the root's files, and the spike's DBs row by row. The DBs are in WAL
    // mode and closed, and reading them left no `-wal` or `-shm` beside them.
    for db in r.dbs() {
        assert!(no_sidecars(&db), "{} has a sidecar file", db.display());
        // The header's read and write versions are 2 in WAL mode.
        let header = fs::read(&db).unwrap();
        assert_eq!(header[18..20], [2, 2], "{} isn't in WAL mode", db.display());
    }
    assert_eq!(r.tree(), before);
    let after: Vec<String> = r.dbs().iter().map(|d| dump(d)).collect();
    assert_eq!(after, dumps);
    assert!(!r.root().join(".config/moa/moa.toml").exists());
    assert!(!r.root().join(".local/state/moa").exists());
}

#[test]
fn a_dry_run_with_names_shows_the_accounts() {
    let r = rig();
    let o = r.dry_run(&["--names"]);
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    // The import reports and the moa.toml agree on the numbers: first mention across the
    // spike's brains, the default brain first.
    for b in ["default", "work"] {
        let s = section(&stdout, &format!("== the {b} brain ==\n"));
        for line in [
            "account #1 is acct-a",
            "account #2 is acct-b",
            "account #3 is codex",
        ] {
            assert!(s.contains(line), "{line:?} in:\n{s}");
        }
    }
    let toml = &stdout[stdout.find("# moa.toml").expect(&stdout)..];
    assert!(toml.contains("[accounts.acct-a]"), "{toml}");
    assert!(
        toml.contains(&r.root().join(".acct-a").display().to_string()),
        "{toml}"
    );
    assert!(toml.contains("moa_account = \"acct-b\""), "{toml}");
    assert!(!toml.contains("account #"), "{toml}");
    let launcher = format!("launcher = \"{}\"", r.root().join("bin/codex").display());
    assert!(toml.contains(&launcher), "{toml}");

    // As JSON: one entry per brain, the moa.toml and no refusals.
    let o = r.dry_run(&["--names", "--json"]);
    assert!(o.status.success(), "{}", err(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let brains = v["brains"].as_array().unwrap();
    assert_eq!(brains.len(), 2, "{v}");
    assert_eq!(brains[1]["brain"], "work");
    assert!(brains[0]["import"]["tables"].is_array(), "{v}");
    assert_eq!(brains[0]["compare"]["differences"], serde_json::json!([]));
    assert_eq!(
        brains[0]["import"]["accounts"][0],
        serde_json::json!({"n": 1, "name": "acct-a"})
    );
    assert!(
        v["moa_toml"]
            .as_str()
            .unwrap()
            .contains("[accounts.acct-a]")
    );
    assert_eq!(v["refusals"], serde_json::json!([]));
}

/// The import numbers an account as the moa.toml does, even where a brain's own first-seen
/// order differs: here the default brain mentions only `acct-b`, so it is `account #1`, and
/// the work brain (whose first session is on `acct-a`) still calls it that.
#[test]
fn every_part_of_the_dry_run_numbers_an_account_the_same() {
    let r = rig();
    let [default, _] = r.dbs();
    fs::remove_file(&default).unwrap();
    let c = Connection::open(&default).unwrap();
    c.execute_batch(moa_store::spike::SCHEMA_SQL).unwrap();
    c.execute(
        "INSERT INTO sessions (session_id, account, cwd) VALUES (?1, 'acct-b', ?2)",
        rusqlite::params![
            "1d0e5f3a-4b6c-4d7e-8f90-a1b2c3d4e5f6",
            r.root().join("private").to_str().unwrap()
        ],
    )
    .unwrap();
    drop(c);

    let o = r.dry_run(&["--names"]);
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    let work = section(&stdout, "== the work brain ==\n");
    for line in [
        "account #1 is acct-b",
        "account #2 is acct-a",
        "account #3 is codex",
    ] {
        assert!(work.contains(line), "{line:?} in:\n{work}");
    }
    // A brain lists only the accounts it mentions, under the shared numbers.
    let default = section(&stdout, "== the default brain ==\n");
    assert!(default.contains("account #1 is acct-b"), "{default}");
    for never in ["account #2", "account #3", "acct-a", "codex"] {
        assert!(!default.contains(never), "{never:?} in:\n{default}");
    }
    let toml = &stdout[stdout.find("# moa.toml").expect(&stdout)..];
    let at = |t: &str| toml.find(t).unwrap_or_else(|| panic!("no {t} in:\n{toml}"));
    assert!(at("[accounts.acct-b]") < at("[accounts.acct-a]"), "{toml}");
    assert!(at("[accounts.acct-a]") < at("[accounts.codex]"), "{toml}");

    // Without names: the work brain's idle session, on `acct-b`, has no transcript, and the
    // warning calls its account #1, as the moa.toml's default brain does.
    let o = r.dry_run(&[]);
    let stdout = out(&o);
    assert!(o.status.success(), "{stdout}{}", err(&o));
    let work = section(&stdout, "== the work brain ==\n");
    let idle = &ids::S2_IDLE[..8];
    let warning = work
        .lines()
        .find(|l| l.contains(idle) && l.contains("transcript missing"))
        .unwrap_or_else(|| panic!("no warning for {idle} in:\n{work}"));
    assert!(warning.contains("(account #1)"), "{warning}");
    let toml = &stdout[stdout.find("# moa.toml").expect(&stdout)..];
    let start = toml.find("[brains.default]\n").expect(toml);
    let default_brain = toml[start..].split("\n[").next().unwrap();
    assert!(
        default_brain.contains("moa_account = \"account #1\""),
        "{toml}"
    );
}

#[test]
fn a_dry_run_says_what_the_switch_would_refuse() {
    let r = rig();
    // An account with no store (the codex sessions'), a brain whose `.env` names no
    // account for its moa, a `moa` with no `moactl` beside it, the flag already there, and
    // a v1 moa running on the default brain.
    fs::remove_dir(r.root().join(".codex")).unwrap();
    r.env_file("work", "MOA_OPEN_ACCOUNT=acct-a\n");
    fs::remove_file(r.root().join("bin/moactl")).unwrap();
    let paths = r.tb.paths();
    fs::create_dir_all(paths.run_dir()).unwrap();
    fs::write(paths.live_flag(), "/tmp/nowhere/moa\n").unwrap();
    let lock = moa_platform::try_hold(paths.open_lock("default", true).unwrap())
        .unwrap()
        .expect("the lock is free");
    // The tree first: a dump taken before it could hide a file the run leaves.
    let before = r.tree();
    let dumps: Vec<String> = r.dbs().iter().map(|d| dump(d)).collect();

    let o = r.dry_run(&[]);
    let (stdout, stderr) = (out(&o), err(&o));
    assert!(o.status.success(), "{stdout}{stderr}");
    let refusals: Vec<&str> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix(REFUSE))
        .collect();
    for want in [
        "account #3 has no folder moa can find; pass --account NAME=STORE (--names shows the name)",
        "the work brain's work.env has no MOA_ACCOUNT; pass --moa-account work=NAME",
        "put a moactl link beside the moa --exe names first",
        "moa is already switched over; moa switch back first",
        "the default brain's moa is running; stop it first with: moa shutdown --brain default",
    ] {
        assert!(refusals.contains(&want), "{want:?} not in {refusals:?}");
    }
    // The rest of the rehearsal still ran.
    assert_eq!(stdout.matches(MATCHES).count(), 2, "{stdout}");
    r.assert_hidden(&format!("{stdout}{stderr}"), &["codex"]);

    // With names, the exe's path is shown.
    let o = r.dry_run(&["--names"]);
    let named = "the switch would refuse: put a moactl link beside ~/bin/moa first";
    assert!(out(&o).contains(named), "{}", out(&o));

    // The switch itself stops at its preflight, with the same lines.
    let o = r.switch(&[OsStr::new("--yes")]);
    assert_eq!(o.status.code(), Some(1), "{}{}", out(&o), err(&o));
    assert!(
        err(&o).contains("the switch can't start: moa is already switched over"),
        "{}",
        err(&o)
    );

    assert_eq!(r.tree(), before);
    let after: Vec<String> = r.dbs().iter().map(|d| dump(d)).collect();
    assert_eq!(after, dumps);
    drop(lock);
}

/// A spike DB that can't be read stops that brain's rehearsal, says so, and the switch would
/// refuse it; the other brain is still rehearsed, and nothing is left behind.
#[test]
fn a_brain_that_cant_be_read_stops_its_rehearsal_and_changes_nothing() {
    let r = rig();
    let [_, work] = r.dbs();
    fs::write(
        &work,
        b"this is not a database, just some bytes to fill a page",
    )
    .unwrap();
    let before = r.tree();

    let o = r.dry_run(&[]);
    let (stdout, stderr) = (out(&o), err(&o));
    assert!(o.status.success(), "{stdout}{stderr}");
    let work = section(&stdout, "== the work brain ==\n");
    assert!(
        work.contains("the rehearsal stopped here: the work brain couldn't be read"),
        "{work}"
    );
    assert!(!work.contains(MATCHES), "{work}");
    let default = section(&stdout, "== the default brain ==\n");
    assert!(default.contains(MATCHES), "{default}");
    assert!(
        stdout.contains(&format!("{REFUSE}the work brain couldn't be read")),
        "{stdout}"
    );
    assert!(
        !stdout.contains("nothing would stop the switch"),
        "{stdout}"
    );
    r.assert_hidden(&format!("{stdout}{stderr}"), &[]);
    assert_eq!(r.tree(), before);
}
