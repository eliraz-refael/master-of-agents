//! `moa switch --dry-run` (L5): each spike brain imported into a temp folder, its export
//! compared with the spike, the moa.toml the switch would write, and what it would refuse.
//! It changes nothing.
//!
//! Each test copies the repo's spike into a TempBrain root (`HOME` and `MOA_ROOT`), at
//! `<root>/private/master-of-agents/spike`, and never runs it. The spike's brains are
//! Typical fixtures: the default brain in the spike's own folder and `work` under
//! `~/.local/share/moa`. Their accounts are the stores `<root>/.acct-a`, `<root>/.acct-b`
//! and `<root>/.codex`.

use std::collections::BTreeMap;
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
        let mut cmd = Command::new(MOA);
        cmd.env_clear().envs(self.tb.env());
        cmd.args(["switch", "--dry-run", "--tz", TYPICAL_TZ])
            .arg("--spike")
            .arg(&self.spike)
            .arg("--exe")
            .arg(&exe)
            .args(more);
        cmd.timeout(std::time::Duration::from_secs(30))
            .output()
            .unwrap()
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

/// Every row of every table of a spike DB, read through a read-only connection.
fn dump(db: &Path) -> String {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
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
    let dumps: Vec<String> = r.dbs().iter().map(|d| dump(d)).collect();
    let before = r.tree();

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

    // Contents: no fixture's text, no account's name, no path of the root's.
    let all = format!("{stdout}{stderr}");
    for token in SpikeFixture::brain(Scenario::Typical).tokens() {
        assert!(!all.contains(&token), "{token:?} in:\n{all}");
    }
    let base = r.root().file_name().unwrap().to_str().unwrap();
    for hidden in ["acct-a", "acct-b", base] {
        assert!(!all.contains(hidden), "{hidden:?} in:\n{all}");
    }

    // Nothing changed: the root's files, and the spike's DBs row by row.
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

    // As JSON: one entry per brain, the moa.toml and no refusals.
    let o = r.dry_run(&["--names", "--json"]);
    assert!(o.status.success(), "{}", err(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let brains = v["brains"].as_array().unwrap();
    assert_eq!(brains.len(), 2, "{v}");
    assert_eq!(brains[1]["brain"], "work");
    assert!(brains[0]["import"]["tables"].is_array(), "{v}");
    assert_eq!(brains[0]["compare"]["differences"], serde_json::json!([]));
    assert_eq!(brains[0]["import"]["accounts"][0], "acct-a");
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
    let dumps: Vec<String> = r.dbs().iter().map(|d| dump(d)).collect();
    let before = r.tree();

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
        "put a moactl link beside ~/bin/moa first",
        "moa is already switched over; moa switch back first",
        "the default brain's moa is running; stop it first with: moa shutdown --brain default",
    ] {
        assert!(refusals.contains(&want), "{want:?} not in {refusals:?}");
    }
    // The rest of the rehearsal still ran.
    assert_eq!(stdout.matches(MATCHES).count(), 2, "{stdout}");
    let all = format!("{stdout}{stderr}");
    let base = r.root().file_name().unwrap().to_str().unwrap();
    for hidden in ["acct-a", "acct-b", "codex", base] {
        assert!(!all.contains(hidden), "{hidden:?} in:\n{all}");
    }

    // The switch itself stops at its preflight, with the same lines.
    let o = Command::new(MOA)
        .env_clear()
        .envs(r.tb.env())
        .args(["switch", "--yes", "--tz", TYPICAL_TZ])
        .arg("--spike")
        .arg(&r.spike)
        .timeout(std::time::Duration::from_secs(30))
        .output()
        .unwrap();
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
