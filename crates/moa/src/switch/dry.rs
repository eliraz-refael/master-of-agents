//! `moa switch --dry-run` (L5): the user's rehearsal of the switch. For each spike brain it
//! takes a `VACUUM INTO` snapshot (the spike DB opened read-only), imports the snapshot into
//! a temporary folder as the switch would, exports that back in the spike's format and
//! compares the export with the snapshot. Then it shows the moa.toml the switch would write
//! and every line that would stop the switch. All its files are in temporary folders, removed
//! when it ends: it changes nothing.
//!
//! What it prints is contents-free: records by table and key, accounts as `account #n` and
//! folders as `folder #n` unless `--names`, each numbered the same everywhere.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use moa_agents::claude::find_transcript;
use moa_core::UtcMs;
use moa_core::config::BrainName;
use moa_platform::Paths;
use moa_store::Store;
use moa_store::compare::{CompareReport, TimeMode, compare_spike};
use moa_store::export::{ExportEnv, export_spike};
use moa_store::import::{IdSource, ImportEnv, ImportReport, snapshot_spike};
use serde_json::json;

use super::spike::SpikeBrainAt;
use super::{Survey, SwitchArgs, survey};
use crate::adopt;

/// One brain's rehearsal: the import's report, then the comparison's, as far as it got.
struct Rehearsal {
    brain: BrainName,
    import: Option<ImportReport>,
    compare: Option<CompareReport>,
    /// Why it stopped short, when it did: a line the switch would refuse on too.
    failed: Option<String>,
    /// The default brain's scope file, which the switch copies to `~/.config/moa/default.md`
    /// (call 19); the other brains' are there already.
    copies_scope: bool,
}

pub fn dry_run(args: &SwitchArgs, paths: &Paths) -> Result<(), String> {
    let s = survey(args, paths)?;
    let rehearsals: Vec<Rehearsal> = s.brains.iter().map(|at| rehearse(at, &s)).collect();
    let mut refusals = s.refusals();
    refusals.extend(rehearsals.iter().filter_map(|r| r.failed.clone()));
    let toml = s.proposal.as_ref().ok().map(|p| p.render(args.names));

    if args.json {
        let brains: Vec<_> = rehearsals
            .iter()
            .map(|r| {
                json!({
                    "brain": r.brain.as_str(),
                    "import": r.import.as_ref().map(|i| i.to_json(args.names)),
                    "compare": r.compare,
                    "failed": r.failed,
                    "copies_scope": r.copies_scope,
                })
            })
            .collect();
        let out = json!({ "brains": brains, "moa_toml": toml, "refusals": refusals });
        println!("{out}");
    } else {
        print!(
            "{}",
            render_text(&rehearsals, toml.as_deref(), &refusals, args.names)
        );
    }
    // Not `eprintln!`, which panics when the terminal is gone.
    let _ = writeln!(std::io::stderr(), "dry run: nothing was changed");
    Ok(())
}

fn render_text(
    rehearsals: &[Rehearsal],
    toml: Option<&str>,
    refusals: &[String],
    names: bool,
) -> String {
    let mut out = String::new();
    for r in rehearsals {
        let _ = writeln!(out, "== the {} brain ==", r.brain);
        if let Some(import) = &r.import {
            out.push_str(&import.render_text(names));
        }
        if let Some(compare) = &r.compare {
            out.push_str(&compare.render_text());
        }
        if r.copies_scope {
            out.push_str("its scope file would be copied to ~/.config/moa/default.md\n");
        }
        if let Some(failed) = &r.failed {
            let _ = writeln!(out, "the rehearsal stopped here: {failed}");
        }
        out.push('\n');
    }
    match toml {
        Some(text) => out.push_str(text),
        None => out.push_str("# no moa.toml: the switch would refuse what's below\n"),
    }
    out.push('\n');
    if refusals.is_empty() {
        out.push_str("nothing would stop the switch\n");
    }
    for line in refusals {
        let _ = writeln!(out, "the switch would refuse: {line}");
    }
    out
}

/// Snapshot, import, export and compare one brain, all in a temporary folder.
fn rehearse(at: &SpikeBrainAt, s: &Survey) -> Rehearsal {
    let mut r = Rehearsal {
        brain: at.name.clone(),
        import: None,
        compare: None,
        failed: None,
        copies_scope: at.name == BrainName::default_brain() && at.scope.is_file(),
    };
    if let Err(e) = rehearse_into(at, s, &mut r) {
        r.failed = Some(format!("the {} brain {e}", at.name));
    }
    r
}

fn rehearse_into(at: &SpikeBrainAt, s: &Survey, r: &mut Rehearsal) -> Result<(), String> {
    let scratch = tempfile::Builder::new()
        .prefix("moa-switch-dry")
        .tempdir()
        .map_err(|e| format!("couldn't be rehearsed: a temporary folder couldn't be made: {e}"))?;
    let dir = scratch.path();
    // One snapshot for the import and the comparison both, so a spike that writes meanwhile
    // can't make them differ. Named as the spike's own file, for the report.
    let snapshot = dir.join("brain.db");
    snapshot_spike(&at.db, &snapshot)
        .map_err(|e| format!("couldn't be read: {}", adopt::import_err(e)))?;
    let (tz, tz_spec) = s.tz.clone();
    let accounts = || {
        s.account_map()
            .map_err(|e| format!("couldn't be rehearsed: {e}"))
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let env = ImportEnv {
        tz: tz.clone(),
        tz_spec,
        now: UtcMs(now),
        brain: at.name.to_string(),
        accounts: accounts()?,
        ids: IdSource::Derived,
        transcript: find_transcript,
    };
    let db = dir.join("moa.db");
    let report = adopt::import_into(&snapshot, &db, env)
        .map_err(|e| format!("couldn't be imported: {e}"))?;
    let notes = report.notes.clone();
    r.import = Some(report);

    let out = dir.join("export.db");
    let env = ExportEnv {
        tz: tz.clone(),
        accounts: accounts()?,
        setup_skipped: None,
    };
    export(&db, &out, &env).map_err(|e| format!("couldn't be exported: {e}"))?;
    let accounts = accounts()?;
    let compared = compare_spike(
        &snapshot,
        &out,
        &notes,
        &TimeMode::Instant(tz),
        Some(&accounts),
    )
    .map_err(|e| format!("couldn't be compared with its export: {e}"))?;
    r.compare = Some(compared);
    Ok(())
}

/// The v1 brain at `db` written out in the spike's format at `out`.
fn export(db: &Path, out: &Path, env: &ExportEnv) -> Result<(), String> {
    let store = Store::open_read_only(db).map_err(adopt::store_err)?;
    export_spike(&store, out, env).map_err(adopt::export_err)?;
    Ok(())
}
