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
    /// Why it stopped short, when it did.
    stopped: Option<Stop>,
    /// The default brain's scope file, which the switch copies to `~/.config/moa/default.md`
    /// (call 19); the other brains' are there already.
    copies_scope: bool,
}

/// Why a rehearsal stopped short.
enum Stop {
    /// The switch would fail there too (the spike's DB can't be read or imported): a line
    /// the switch would refuse on.
    Switch(String),
    /// Only the rehearsal of the way back failed (the export, or the comparison): the switch
    /// itself doesn't do these.
    Rehearsal(String),
}

impl Stop {
    fn line(&self) -> &str {
        match self {
            Stop::Switch(l) | Stop::Rehearsal(l) => l,
        }
    }
}

pub fn dry_run(args: &SwitchArgs, paths: &Paths) -> Result<(), String> {
    let s = survey(args, paths)?;
    let rehearsals: Vec<Rehearsal> = s.brains.iter().map(|at| rehearse(at, &s)).collect();
    let mut refusals = s.refusals();
    refusals.extend(rehearsals.iter().filter_map(|r| match &r.stopped {
        Some(Stop::Switch(line)) => Some(line.clone()),
        _ => None,
    }));
    let way_back = way_back(&rehearsals);
    let toml = s.proposal.as_ref().ok().map(|p| p.render(args.names));

    let text = if args.json {
        let brains: Vec<_> = rehearsals
            .iter()
            .map(|r| {
                json!({
                    "brain": r.brain.as_str(),
                    "import": r.import.as_ref().map(|i| i.to_json(args.names)),
                    "compare": r.compare,
                    "stopped": r.stopped.as_ref().map(Stop::line),
                    "copies_scope": r.copies_scope,
                })
            })
            .collect();
        let out = json!({
            "brains": brains,
            "moa_toml": toml,
            "way_back": way_back,
            "refusals": refusals,
        });
        format!("{out}\n")
    } else {
        render_text(
            &rehearsals,
            toml.as_deref(),
            &way_back,
            &refusals,
            args.names,
        )
    };
    // Neither `print!` nor `eprintln!`, which panic when the pipe or terminal is gone.
    let _ = std::io::stdout().write_all(text.as_bytes());
    let _ = writeln!(std::io::stderr(), "dry run: nothing was changed");
    Ok(())
}

/// What the rehearsal says about the way back (`moa switch back` exports the brains again):
/// how many places an export differs from the spike, and the brains it couldn't check.
fn way_back(rehearsals: &[Rehearsal]) -> Vec<String> {
    let mut out = Vec::new();
    let differ: usize = rehearsals
        .iter()
        .filter_map(|r| r.compare.as_ref())
        .map(|c| c.differences.len())
        .sum();
    if differ > 0 {
        out.push(format!(
            "the way back would lose or change what the spike has, in {differ} {} (see above)",
            if differ == 1 { "place" } else { "places" }
        ));
    }
    for r in rehearsals {
        if matches!(r.stopped, Some(Stop::Rehearsal(_))) {
            out.push(format!(
                "the way back wasn't checked for the {} brain (see above)",
                r.brain
            ));
        }
    }
    out
}

fn render_text(
    rehearsals: &[Rehearsal],
    toml: Option<&str>,
    way_back: &[String],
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
        if let Some(stop) = &r.stopped {
            let _ = writeln!(out, "the rehearsal stopped here: {}", stop.line());
        }
        out.push('\n');
    }
    match toml {
        Some(text) => out.push_str(text),
        None => out.push_str("# no moa.toml: the switch would refuse what's below\n"),
    }
    out.push('\n');
    for line in way_back {
        let _ = writeln!(out, "{line}");
    }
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
        stopped: None,
        copies_scope: at.name == BrainName::default_brain() && at.scope.is_file(),
    };
    if let Err(stop) = rehearse_into(at, s, &mut r) {
        r.stopped = Some(stop);
    }
    r
}

fn rehearse_into(at: &SpikeBrainAt, s: &Survey, r: &mut Rehearsal) -> Result<(), Stop> {
    let b = &at.name;
    let rehearsal = |what: String, e: &dyn std::fmt::Display| {
        Stop::Rehearsal(format!("the rehearsal couldn't {what}: {e}"))
    };
    // Removed when this returns. A Ctrl-C (or a kill) before then leaves it behind: a private
    // (0700) folder in the system's temp folder, holding a copy of the spike's brain.
    let scratch = tempfile::Builder::new()
        .prefix("moa-switch-dry")
        .tempdir()
        .map_err(|e| rehearsal(format!("make a temporary folder for the {b} brain"), &e))?;
    let dir = scratch.path();
    // One snapshot for the import and the comparison both, so a spike that writes meanwhile
    // can't make them differ. Named as the spike's own file, for the report.
    let snapshot = dir.join("brain.db");
    snapshot_spike(&at.db, &snapshot).map_err(|e| {
        Stop::Switch(format!(
            "the {b} brain couldn't be read: {}",
            adopt::import_err(e)
        ))
    })?;
    let (tz, tz_spec) = s.tz.clone();
    let accounts = || {
        s.account_map()
            .map_err(|e| rehearsal(format!("number the {b} brain's accounts"), &e))
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let env = ImportEnv {
        tz: tz.clone(),
        tz_spec,
        now: UtcMs(now),
        brain: b.to_string(),
        accounts: accounts()?,
        ids: IdSource::Derived,
        transcript: find_transcript,
    };
    let db = dir.join("moa.db");
    let report = adopt::import_into(&snapshot, &db, env)
        .map_err(|e| Stop::Switch(format!("the {b} brain couldn't be imported: {e}")))?;
    let notes = report.notes.clone();
    r.import = Some(report);

    let out = dir.join("export.db");
    let env = ExportEnv {
        tz: tz.clone(),
        accounts: accounts()?,
        setup_skipped: None,
    };
    export(&db, &out, &env).map_err(|e| rehearsal(format!("export the {b} brain"), &e))?;
    let accounts = accounts()?;
    let compared = compare_spike(
        &snapshot,
        &out,
        &notes,
        &TimeMode::Instant(tz),
        Some(&accounts),
    )
    .map_err(|e| rehearsal(format!("compare the {b} brain's export with the spike"), &e))?;
    r.compare = Some(compared);
    Ok(())
}

/// The v1 brain at `db` written out in the spike's format at `out`.
fn export(db: &Path, out: &Path, env: &ExportEnv) -> Result<(), String> {
    let store = Store::open_read_only(db).map_err(adopt::store_err)?;
    export_spike(&store, out, env).map_err(adopt::export_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use moa_store::compare::{DiffWhat, Difference};

    use super::*;

    fn rehearsal(brain: &str, compare: Option<CompareReport>, stopped: Option<Stop>) -> Rehearsal {
        Rehearsal {
            brain: BrainName::parse(brain).unwrap(),
            import: None,
            compare,
            stopped,
            copies_scope: false,
        }
    }

    fn differing(n: usize) -> CompareReport {
        let d = Difference {
            table: "sessions",
            key: "#1".into(),
            what: DiffWhat::Missing,
        };
        CompareReport {
            excluded: 0,
            differences: vec![d; n],
        }
    }

    /// A difference is the way back's, not a refusal of the switch's: the closing lines say
    /// so before "nothing would stop the switch".
    #[test]
    fn differences_close_with_the_way_back_not_a_refusal() {
        let rs = [
            rehearsal("default", Some(differing(2)), None),
            rehearsal(
                "work",
                None,
                Some(Stop::Rehearsal(
                    "the rehearsal couldn't export the work brain: x".into(),
                )),
            ),
        ];
        let way_back = way_back(&rs);
        assert_eq!(
            way_back,
            [
                "the way back would lose or change what the spike has, in 2 places (see above)",
                "the way back wasn't checked for the work brain (see above)",
            ]
        );
        let text = render_text(&rs, Some("# moa.toml\n"), &way_back, &[], false);
        let tail: Vec<&str> = text.lines().rev().take(3).collect();
        assert_eq!(
            tail,
            [
                "nothing would stop the switch",
                way_back[1].as_str(),
                way_back[0].as_str(),
            ],
            "{text}"
        );
        assert!(
            text.contains("the rehearsal stopped here: the rehearsal couldn't export"),
            "{text}"
        );
        assert!(!text.contains("the switch would refuse"), "{text}");

        // A clean comparison says nothing about the way back.
        assert!(way_back_is_empty(&[rehearsal(
            "default",
            Some(differing(0)),
            None
        )]));
    }

    fn way_back_is_empty(rs: &[Rehearsal]) -> bool {
        way_back(rs).is_empty()
    }
}
