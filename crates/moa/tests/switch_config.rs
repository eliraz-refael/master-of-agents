//! moa.toml from the spike's own config (L4): its brains, their `.env` files, the account
//! strings in its tables and the Claude account stores its hook is installed in.
//!
//! Each test builds a spike's files under its own /tmp root: the spike's folder (its launcher
//! is a stub that is never run), its brain DBs, the `.env` files and the stores
//! `<root>/.claude-acct-a` and `<root>/.claude-acct-b`. The spike records an account as its
//! store's folder name without the dot (`claude-acct-a`), or as the store's path.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use moa_core::config::{AccountName, BrainName, Config};
use moa_core::route::{Route, route};
use serde_json::json;
use tempfile::TempDir;

// The switch's pure parts, as the binary has them (it has no library to link): they use
// nothing of the binary's own. `toml.rs` finds the others as `super::`.
#[path = "../src/switch/overrides.rs"]
mod overrides;
#[path = "../src/switch/spike.rs"]
mod spike;
#[path = "../src/switch/toml.rs"]
mod toml;

use overrides::Overrides;
use spike::{SpikeHome, read_env_file};
use toml::Proposal;

fn brain(s: &str) -> BrainName {
    BrainName::parse(s).unwrap()
}

fn acct(s: &str) -> AccountName {
    AccountName::parse(s).unwrap()
}

/// A spike's home under a /tmp root.
struct Home {
    _dir: TempDir,
    root: PathBuf,
    spike: PathBuf,
    /// A folder for `PATH`, holding the account launchers a test puts there.
    bin: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::Builder::new()
            .prefix("moa-swcfg")
            .tempdir_in("/tmp")
            .unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let spike = root.join("private/master-of-agents/spike");
        fs::create_dir_all(spike.join("moa-proto")).unwrap();
        fs::create_dir_all(spike.join("master-chat")).unwrap();
        // The spike's launcher: a stub, never run.
        executable(&spike.join("moa-proto/moa"));
        fs::write(spike.join("master-chat/private-scope.md"), "scope\n").unwrap();
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        Home {
            _dir: dir,
            root,
            spike,
            bin,
        }
    }

    fn path_env(&self) -> OsString {
        self.bin.clone().into_os_string()
    }

    fn home(&self) -> SpikeHome {
        SpikeHome {
            spike: self.spike.clone(),
            home: self.root.clone(),
        }
    }

    fn r(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn rs(&self, rel: &str) -> String {
        self.r(rel).to_str().unwrap().to_string()
    }

    /// A spike brain DB with sessions on `accounts` and, when given, the setup's skipped
    /// list, in place of any there.
    fn db(&self, db: &Path, accounts: &[&str], skipped: Option<&[&str]>) {
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let _ = fs::remove_file(db);
        let conn = rusqlite::Connection::open(db).unwrap();
        conn.execute_batch(moa_store::spike::SCHEMA_SQL).unwrap();
        for (i, a) in accounts.iter().enumerate() {
            conn.execute(
                "INSERT INTO sessions (session_id, account, cwd) VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("s{i}"), a, self.rs("private/lantern")],
            )
            .unwrap();
        }
        if let Some(names) = skipped {
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('setup_skipped', ?1)",
                [json!(names).to_string()],
            )
            .unwrap();
        }
    }

    fn default_db(&self, accounts: &[&str], skipped: Option<&[&str]>) {
        self.db(&self.spike.join("master-chat/brain.db"), accounts, skipped);
    }

    fn brain_db(&self, b: &str, accounts: &[&str], skipped: Option<&[&str]>) {
        self.db(
            &self.r(&format!(".local/share/moa/{b}/brain.db")),
            accounts,
            skipped,
        );
    }

    fn env(&self, b: &str, text: &str) {
        let p = self.r(&format!(".config/moa/{b}.env"));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// An account store, with the spike's hook in its settings when `hooked` (its command
    /// starting with `prefix`, the limits as the spike's setup writes them there), and `env`.
    fn store(&self, name: &str, hooked: bool, prefix: &str, env: &[(&str, String)]) {
        let dir = self.r(&format!(".{name}"));
        fs::create_dir_all(&dir).unwrap();
        let command = format!(
            "{prefix}bash '{}/master-chat/hooks/track.sh' # moa-spike",
            self.spike.display()
        );
        let mut s = json!({});
        if hooked {
            s["hooks"] = json!({
                "Stop": [{"hooks": [{"type": "command", "command": command, "timeout": 5}]}],
                "SessionStart": [{"hooks": [{"type": "command", "command": command}]}],
            });
        }
        if !env.is_empty() {
            let env: BTreeMap<&str, &String> = env.iter().map(|(k, v)| (*k, v)).collect();
            s["env"] = json!(env);
        }
        fs::write(dir.join("settings.json"), s.to_string()).unwrap();
    }

    /// The spike as the brief's fixture has it: sessions on `claude-acct-a` and on the path
    /// of `.claude-acct-b`; `.claude-acct-a` sends its sessions to work, except under
    /// `~/private`; `.claude-acct-b` works only under `~/private`. moa itself runs on
    /// `.claude-acct-b` (written as a path) for the default brain and on `claude-acct-a`
    /// for work.
    fn typical(&self) {
        let b_path = self.rs(".claude-acct-b");
        self.default_db(&["claude-acct-a", &b_path], Some(&["claude-x"]));
        self.brain_db("work", &["claude-acct-a"], Some(&["claude-y", "claude-x"]));
        // As the spike's setup writes them: in the hook command and again in `env`.
        self.store(
            "claude-acct-a",
            true,
            "MOA_EXCEPT_UNDER=\"$HOME/private\" MOA_ACCOUNT_BRAIN=work ",
            &[
                ("MOA_ACCOUNT_BRAIN", "work".into()),
                ("MOA_EXCEPT_UNDER", self.rs("private")),
            ],
        );
        self.store(
            "claude-acct-b",
            true,
            "MOA_ONLY_UNDER=\"$HOME/private\" ",
            &[("MOA_ONLY_UNDER", self.rs("private"))],
        );
        self.env(
            "default",
            &format!("MOA_ACCOUNT={b_path}\nMOA_OPEN_ACCOUNT={b_path}\n"),
        );
        self.env(
            "work",
            "MOA_ACCOUNT=claude-acct-a\nMOA_OPEN_ACCOUNT=claude-acct-a\n",
        );
    }

    fn build(&self, o: &Overrides, names: bool) -> Result<Proposal, Vec<String>> {
        let home = self.home();
        let path = self.path_env();
        Proposal::build(&home, &home.brains(), o, Some(&path), names).proposal
    }

    /// The accounts in `account #n` order, as `build` numbers them, refused or not.
    fn numbering(&self) -> Vec<(String, Option<PathBuf>)> {
        let home = self.home();
        let path = self.path_env();
        let built = Proposal::build(&home, &home.brains(), &no_overrides(), Some(&path), false);
        built
            .numbering
            .into_iter()
            .map(|a| (a.name, a.store))
            .collect()
    }
}

fn executable(p: &Path) {
    fs::write(p, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn no_overrides() -> Overrides {
    Overrides {
        accounts: Vec::new(),
        folders: BTreeMap::new(),
        moa_account: BTreeMap::new(),
    }
}

/// The bash on `PATH`: the spike's launcher writes its `.env` files with bash's `printf %q`.
fn bash() -> PathBuf {
    moa_platform::which("bash", std::env::var_os("PATH").as_deref())
        .expect("bash on PATH (or run inside `nix develop`)")
}

#[test]
fn env_files_read_the_way_the_spike_wrote_them() {
    let text = "MOA_ACCOUNT=claude-acct-a\n\
                MOA_OPEN_ACCOUNT=/tmp/r/.claude-acct-b\n\
                \n\
                # a comment\n\
                SPACED=a\\ b\n\
                LINES=$'a\\nb'\n\
                QUOTED='it''s'\n\
                EMPTY=''\n";
    let env = read_env_file(text).unwrap();
    assert_eq!(env["MOA_ACCOUNT"], "claude-acct-a");
    assert_eq!(env["MOA_OPEN_ACCOUNT"], "/tmp/r/.claude-acct-b");
    assert_eq!(env["SPACED"], "a b");
    assert_eq!(env["LINES"], "a\nb");
    assert_eq!(env["QUOTED"], "its");
    assert_eq!(env["EMPTY"], "");
    assert_eq!(env.len(), 6, "{env:?}");

    // What bash's own `printf %q` writes reads back as the value it was given.
    let values = [
        "claude-acct-a",
        "/tmp/r/private/a b",
        "a\nb",
        "tab\there",
        "it's \"q\" $HOME `x` \\ ~",
        "Lantern ✦ é",
        "",
    ];
    let out = Command::new(bash())
        .arg("-c")
        .arg(r#"i=0; for v in "$@"; do printf 'V%d=%q\n' "$i" "$v"; i=$((i+1)); done"#)
        .arg("_")
        .args(values)
        .output()
        .unwrap();
    assert!(out.status.success());
    let written = String::from_utf8(out.stdout).unwrap();
    let env = read_env_file(&written).unwrap_or_else(|n| panic!("line {n} of:\n{written}"));
    for (i, v) in values.iter().enumerate() {
        assert_eq!(env[&format!("V{i}")], *v, "{written}");
    }
}

#[test]
fn a_bad_env_line_names_its_line() {
    assert_eq!(
        read_env_file("MOA_OPEN_ACCOUNT=x\nMOA_ACCOUNT=\"x\n"),
        Err(2)
    );
    for bad in [
        "MOA_ACCOUNT='x",
        "MOA_ACCOUNT=$'x",
        "MOA_ACCOUNT=x y",
        "MOA_ACCOUNT=$(id)",
        "MOA_ACCOUNT=x;y",
        "not an assignment",
        "1X=y",
    ] {
        assert_eq!(read_env_file(&format!("A=b\n\n{bad}\n")), Err(3), "{bad}");
    }
}

#[test]
fn the_spike_is_found_from_the_moa_on_path() {
    let h = Home::new();
    h.typical();
    // `moa` on PATH is a link to the spike's launcher.
    std::os::unix::fs::symlink(h.spike.join("moa-proto/moa"), h.bin.join("moa")).unwrap();
    let path = h.path_env();
    let found = SpikeHome::find(None, &h.root, Some(&path)).unwrap();
    assert_eq!(found.spike, h.spike);
    assert_eq!(found.home, h.root);
    let given = SpikeHome::find(Some(&h.spike), &h.root, None).unwrap();
    assert_eq!(given.spike, h.spike);

    let brains = found.brains();
    let names: Vec<&str> = brains.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["default", "work"]);
    assert_eq!(brains[0].db, h.spike.join("master-chat/brain.db"));
    assert_eq!(brains[0].env_file, h.r(".config/moa/default.env"));
    assert_eq!(
        brains[0].scope,
        h.spike.join("master-chat/private-scope.md")
    );
    assert_eq!(brains[1].db, h.r(".local/share/moa/work/brain.db"));
    assert_eq!(brains[1].env_file, h.r(".config/moa/work.env"));
    assert_eq!(brains[1].scope, h.r(".config/moa/work.md"));

    // A `moa` that isn't the spike's, no `moa` at all, and a folder that isn't the spike.
    fs::remove_file(h.bin.join("moa")).unwrap();
    assert!(SpikeHome::find(None, &h.root, Some(&path)).is_err());
    executable(&h.bin.join("moa"));
    assert!(SpikeHome::find(None, &h.root, Some(&path)).is_err());
    assert!(SpikeHome::find(Some(&h.root), &h.root, None).is_err());

    // A spike with no brain DB at all has nothing to switch.
    fs::remove_file(h.spike.join("master-chat/brain.db")).unwrap();
    fs::remove_file(h.r(".local/share/moa/work/brain.db")).unwrap();
    let all = h.build(&no_overrides(), true).unwrap_err().join("\n");
    assert!(all.contains("the spike has no brains"), "{all}");
}

#[test]
fn accounts_come_from_the_tables_and_the_hooked_stores() {
    let h = Home::new();
    h.typical();
    // A third store with the spike's hook that no table names, and one without the hook.
    h.store("claude-acct-c", true, "", &[]);
    h.store("claude-acct-d", false, "", &[]);
    executable(&h.bin.join("claude-acct-a"));

    let p = h.build(&no_overrides(), true).unwrap();
    let names: Vec<&str> = p.accounts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["claude-acct-a", "claude-acct-b", "claude-acct-c"]);

    let a = &p.accounts[0];
    assert_eq!(a.store, h.r(".claude-acct-a"));
    assert_eq!(a.brain, Some(brain("work")));
    assert_eq!(a.except, [h.r("private")]);
    assert!(a.only.is_empty());
    // On the test's PATH.
    assert_eq!(a.launcher, Some(h.bin.join("claude-acct-a")));

    let b = &p.accounts[1];
    assert_eq!(b.store, h.r(".claude-acct-b"));
    assert_eq!(b.brain, None);
    assert!(b.except.is_empty());
    assert_eq!(b.only, [h.r("private")]);
    // Not on it.
    assert_eq!(b.launcher, None);

    assert_eq!(p.accounts[2].store, h.r(".claude-acct-c"));

    // Without names, the view names no account and none of their folders.
    let view = p.render(false);
    for hidden in ["acct-a", "acct-b", "acct-c"] {
        assert!(!view.contains(hidden), "{view}");
    }
    for label in ["account #1", "account #2", "account #3"] {
        assert!(view.contains(label), "{view}");
    }
    let named = p.render(true);
    assert!(named.contains("claude-acct-a"), "{named}");
}

#[test]
fn an_override_names_an_account_and_its_store() {
    let h = Home::new();
    h.typical();
    let o = Overrides::from_flags(&["lead=~/.claude-acct-a".into()], &[], &[], &h.root).unwrap();
    let p = h.build(&o, true).unwrap();
    let names: Vec<&str> = p.accounts.iter().map(|a| a.name.as_str()).collect();
    // Every spelling of that store is the override's name, and moa's own account follows.
    assert_eq!(names, ["lead", "claude-acct-b"]);
    assert_eq!(p.accounts[0].brain, Some(brain("work")));
    let work = p.brains.iter().find(|b| b.name == brain("work")).unwrap();
    assert_eq!(work.moa_account, acct("lead"));
}

#[test]
fn an_account_with_no_store_is_unresolved() {
    let h = Home::new();
    h.typical();
    // Sessions on an account no store on this machine belongs to, seen first.
    fs::remove_file(h.spike.join("master-chat/brain.db")).unwrap();
    h.default_db(&["claude-ghost", "claude-acct-a"], None);

    let refusals = h.build(&no_overrides(), false).unwrap_err();
    let all = refusals.join("\n");
    assert!(all.contains("account #1"), "{all}");
    assert!(all.contains("--account"), "{all}");
    assert!(!all.contains("ghost"), "{all}");

    let named = h.build(&no_overrides(), true).unwrap_err().join("\n");
    assert!(named.contains("claude-ghost"), "{named}");

    // `--account` gives it a store.
    let o = Overrides::from_flags(
        &[format!("claude-ghost={}", h.rs(".claude-acct-d"))],
        &[],
        &[],
        &h.root,
    )
    .unwrap();
    fs::create_dir_all(h.r(".claude-acct-d")).unwrap();
    let p = h.build(&o, false).unwrap();
    assert_eq!(p.accounts[0].name, acct("claude-ghost"));
    assert_eq!(p.accounts[0].store, h.r(".claude-acct-d"));
}

/// The numbers the refusals give are the proposal's order, and the dry run numbers the
/// import's reports by them: `numbering` gives them even when the proposal is refused.
#[test]
fn the_numbering_is_the_proposals_refused_or_not() {
    let h = Home::new();
    h.typical();
    let p = h.build(&no_overrides(), true).unwrap();
    let proposed: Vec<_> = p
        .accounts
        .iter()
        .map(|a| (a.name.to_string(), Some(a.store.clone())))
        .collect();
    assert_eq!(h.numbering(), proposed);
    assert_eq!(
        p.numbered(),
        ["claude-acct-a", "claude-acct-b", "claude-x", "claude-y"]
    );

    h.default_db(&["claude-ghost", "claude-acct-a"], None);
    let n = h.numbering();
    assert_eq!(n[0], ("claude-ghost".to_string(), None));
    assert_eq!(n[1].0, "claude-acct-a");
    let all = h.build(&no_overrides(), false).unwrap_err().join("\n");
    assert!(all.contains("account #1 has no folder"), "{all}");
}

#[test]
fn the_written_moa_toml_parses_and_routes_as_the_spike_did() {
    let h = Home::new();
    h.typical();
    let p = h.build(&no_overrides(), true).unwrap();
    let text = p.to_toml();
    let config = Config::parse(&text, &h.root).unwrap_or_else(|e| panic!("{e}\n{text}"));

    let a = acct("claude-acct-a");
    let b = acct("claude-acct-b");
    let default = BrainName::default_brain();
    assert_eq!(
        route(&config, Some(&a), &h.r("work/x"), None),
        Route::Brain(brain("work"))
    );
    assert_eq!(
        route(&config, Some(&a), &h.r("private/x"), Some(&default)),
        Route::Brain(default.clone())
    );
    assert_eq!(
        route(&config, Some(&b), &h.r("work/x"), None),
        Route::NotAvailable
    );

    let d = &config.brains[&default];
    assert_eq!(d.moa_account, Some(b.clone()));
    assert_eq!(d.open_account, Some(b.clone()));
    assert_eq!(d.spike_db, Some(h.spike.join("master-chat/brain.db")));
    let w = &config.brains[&brain("work")];
    assert_eq!(w.moa_account, Some(a.clone()));
    assert_eq!(w.spike_db, Some(h.r(".local/share/moa/work/brain.db")));
    assert_eq!(config.accounts[&a].store, h.r(".claude-acct-a"));
    assert_eq!(
        config.setup.skipped,
        [acct("claude-x"), acct("claude-y")],
        "the union of the brains' skipped accounts"
    );
}

#[test]
fn the_default_brains_folders_are_the_except_folders() {
    let h = Home::new();
    h.typical();
    let p = h.build(&no_overrides(), true).unwrap();
    let folders = |p: &Proposal, b: &str| {
        p.brains
            .iter()
            .find(|x| x.name == brain(b))
            .unwrap()
            .folders
            .clone()
    };
    assert_eq!(folders(&p, "default"), [h.r("private")]);
    assert!(folders(&p, "work").is_empty());

    let o = Overrides::from_flags(
        &[],
        &[
            format!("work={}:{}", h.rs("work"), h.rs("lab")),
            "default=~/private/lantern".into(),
        ],
        &[],
        &h.root,
    )
    .unwrap();
    let p = h.build(&o, true).unwrap();
    assert_eq!(folders(&p, "work"), [h.r("work"), h.r("lab")]);
    assert_eq!(folders(&p, "default"), [h.r("private/lantern")]);
    Config::parse(&p.to_toml(), &h.root).unwrap();

    // `--folders` for a brain the spike doesn't have is refused.
    let o = Overrides::from_flags(&[], &["home=/tmp/x".into()], &[], &h.root).unwrap();
    let all = h.build(&o, true).unwrap_err().join("\n");
    assert!(all.contains("home"), "{all}");
}

#[test]
fn a_brain_without_moa_account_is_refused() {
    let h = Home::new();
    h.typical();
    h.env("work", "MOA_OPEN_ACCOUNT=claude-acct-a\n");
    let all = h.build(&no_overrides(), false).unwrap_err().join("\n");
    assert!(all.contains("--moa-account work=NAME"), "{all}");

    let o = Overrides::from_flags(&[], &[], &["work=claude-acct-a".into()], &h.root).unwrap();
    let p = h.build(&o, true).unwrap();
    let work = p.brains.iter().find(|b| b.name == brain("work")).unwrap();
    assert_eq!(work.moa_account, acct("claude-acct-a"));

    // A missing file is the same as no MOA_ACCOUNT; a bad line names its file and line.
    fs::remove_file(h.r(".config/moa/work.env")).unwrap();
    let all = h.build(&no_overrides(), true).unwrap_err().join("\n");
    assert!(all.contains("--moa-account work=NAME"), "{all}");
    h.env("work", "MOA_OPEN_ACCOUNT=x\nMOA_ACCOUNT=\"x\n");
    let all = h.build(&no_overrides(), true).unwrap_err().join("\n");
    assert!(all.contains("work.env line 2"), "{all}");
}

#[test]
fn the_limits_are_read_where_the_spike_reads_them() {
    let h = Home::new();
    h.typical();
    // Set up before the plugin: the limits only in the hook command, `$HOME` and the
    // setup's `\$` escape in it.
    h.store(
        "claude-acct-a",
        true,
        "MOA_EXCEPT_UNDER=\"$HOME/private:${HOME}/we\\$ird\" MOA_ACCOUNT_BRAIN='work' ",
        &[],
    );
    h.store(
        "claude-acct-b",
        true,
        "MOA_ONLY_UNDER=\"$HOME/private\" ",
        &[],
    );
    let p = h.build(&no_overrides(), true).unwrap();
    let a = &p.accounts[0];
    assert_eq!(a.brain, Some(brain("work")));
    assert_eq!(a.except, [h.r("private"), h.r("we$ird")]);
    assert_eq!(p.accounts[1].only, [h.r("private")]);
    let config = Config::parse(&p.to_toml(), &h.root).unwrap();
    assert_eq!(
        route(&config, Some(&acct("claude-acct-b")), &h.r("work/x"), None),
        Route::NotAvailable,
        "the fence holds"
    );

    // In both places and the same: the typical fixture, as the setup writes it.
    h.typical();
    let p = h.build(&no_overrides(), true).unwrap();
    assert_eq!(p.accounts[0].except, [h.r("private")]);
    assert_eq!(p.accounts[1].only, [h.r("private")]);

    // Only in `env`: a command with no limits of its own falls back to it.
    h.store(
        "claude-acct-b",
        true,
        "",
        &[("MOA_ONLY_UNDER", h.rs("private"))],
    );
    let p = h.build(&no_overrides(), true).unwrap();
    assert_eq!(p.accounts[1].only, [h.r("private")]);

    // In both and different: refused, the store a number unless names are shown.
    h.store(
        "claude-acct-b",
        true,
        "MOA_ONLY_UNDER=\"$HOME/private\" ",
        &[("MOA_ONLY_UNDER", h.rs("private/lantern"))],
    );
    let all = h.build(&no_overrides(), false).unwrap_err().join("\n");
    assert!(all.contains("account #2: "), "{all}");
    assert!(all.contains("different folder limits"), "{all}");
    assert!(!all.contains("acct-b") && !all.contains(".claude"), "{all}");
    let named = h.build(&no_overrides(), true).unwrap_err().join("\n");
    assert!(
        named.contains(&format!("claude-acct-b ({})", h.rs(".claude-acct-b"))),
        "{named}"
    );

    // A command bash would expand some other way can't be read.
    h.store("claude-acct-b", true, "MOA_ONLY_UNDER=$(pwd) ", &[]);
    let all = h.build(&no_overrides(), false).unwrap_err().join("\n");
    assert!(
        all.contains("account #2: its moa hook command can't be read"),
        "{all}"
    );
}

#[test]
fn the_default_view_and_refusals_hold_no_path() {
    let h = Home::new();
    h.typical();
    executable(&h.bin.join("claude-acct-a"));
    // Every part of the root: its folder's name is unique to it.
    let base = h.root.file_name().unwrap().to_str().unwrap().to_string();
    let clean = |line: &str| !line.contains(&base) && !line.contains("/tmp");

    let p = h.build(&no_overrides(), true).unwrap();
    let view = p.render(false);
    assert!(clean(&view), "{view}");
    assert!(view.contains("folder #1"), "{view}");
    assert!(view.contains("(the spike's DB)"), "{view}");
    // What is written still has every path.
    assert!(p.to_toml().contains(&h.rs("private")));

    // Refusals of each kind, without names.
    h.default_db(&["claude-ghost"], None);
    h.env("work", "MOA_ACCOUNT=\"x\n");
    h.store(
        "claude-acct-b",
        true,
        "MOA_ONLY_UNDER=\"$HOME/private\" ",
        &[("MOA_ONLY_UNDER", h.rs("private/lantern"))],
    );
    let refusals = h.build(&no_overrides(), false).unwrap_err();
    assert!(refusals.len() >= 3, "{refusals:?}");
    for line in &refusals {
        assert!(clean(line), "{line}");
    }

    // A moa.toml that doesn't load: one folder for two brains.
    let h = Home::new();
    h.typical();
    let o =
        Overrides::from_flags(&[], &[format!("work={}", h.rs("private"))], &[], &h.root).unwrap();
    let refusals = h.build(&o, false).unwrap_err();
    assert!(refusals[0].contains("folder #1"), "{refusals:?}");
    for line in &refusals {
        assert!(clean(line), "{line}");
    }
}
