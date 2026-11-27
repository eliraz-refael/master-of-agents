use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use moa_platform::{Paths, PathsError, TmuxSocket, ensure_private_dir, sandbox_root, server_name};

fn p(root: &str) -> Paths {
    Paths::with_root(Path::new(root))
}
fn vars(root: Option<&str>, home: Option<&str>) -> Result<Paths, PathsError> {
    Paths::from_vars(root.map(Into::into), home.map(Into::into), 501)
}
fn tmp() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("moa")
        .tempdir_in("/tmp")
        .unwrap()
}

#[test]
fn moa_root_moves_every_path() {
    let x = p("/r");
    assert_eq!(x.config_dir(), Path::new("/r/.config/moa"));
    assert_eq!(x.config_file(), Path::new("/r/.config/moa/moa.toml"));
    assert_eq!(x.data_dir(), Path::new("/r/.local/share/moa"));
    assert_eq!(x.brain_dir("work"), Path::new("/r/.local/share/moa/work"));
    assert_eq!(
        x.db("default"),
        Path::new("/r/.local/share/moa/default/moa.db")
    );
    assert_eq!(
        x.backups("work"),
        Path::new("/r/.local/share/moa/work/backups")
    );
    assert_eq!(x.state_dir(), Path::new("/r/.local/state/moa"));
    assert_eq!(x.run_dir(), Path::new("/r/.local/state/moa/run"));
    assert_eq!(
        x.lock("work"),
        Path::new("/r/.local/state/moa/run/work.lock")
    );
    assert_eq!(
        x.start_lock("work"),
        Path::new("/r/.local/state/moa/run/work.start")
    );
    assert_eq!(
        x.socket("work").unwrap(),
        Path::new("/r/.local/state/moa/run/work.sock")
    );
    assert_eq!(
        x.spool("work"),
        Path::new("/r/.local/state/moa/spool/work.jsonl")
    );
    assert_eq!(x.log_dir(), Path::new("/r/.local/state/moa/logs"));
    assert_eq!(
        x.log("work"),
        Path::new("/r/.local/state/moa/logs/work.log")
    );
    assert_eq!(
        x.stderr_log("work"),
        Path::new("/r/.local/state/moa/logs/work.stderr.log")
    );
    assert_eq!(x.launch_agents_dir(), Path::new("/r/Library/LaunchAgents"));
    assert_eq!(x.systemd_user_dir(), Path::new("/r/.config/systemd/user"));
    assert!(x.is_sandboxed());
}

#[test]
fn moa_root_wins_over_home() {
    assert_eq!(
        vars(Some("/r"), Some("/home/u")).unwrap().home(),
        Path::new("/r")
    );
    let y = vars(None, Some("/home/u")).unwrap();
    assert_eq!(y.home(), Path::new("/home/u"));
    assert!(!y.is_sandboxed());
}

#[test]
fn bad_roots_and_no_home_are_refused() {
    assert_eq!(
        vars(Some("rel"), None).unwrap_err().to_string(),
        "MOA_ROOT must be a full path"
    );
    assert_eq!(
        vars(None, None).unwrap_err().to_string(),
        "can't tell your home folder: HOME isn't set"
    );
}

/// L8: the real home opens only while the switch flag (`<state>/v1-live`) exists; a
/// sandbox needs none.
#[test]
fn the_real_home_opens_with_the_flag() {
    assert!(
        vars(Some("/r"), Some("/home/u"))
            .unwrap()
            .check_live()
            .is_ok()
    );
    assert_eq!(
        vars(None, Some("/home/u")).unwrap().live_flag(),
        Path::new("/home/u/.local/state/moa/v1-live")
    );
    let t = tmp();
    let home = t.path().to_str().unwrap();
    let real = vars(None, Some(home)).unwrap();
    assert!(!real.is_sandboxed());
    let refused = real.check_live().unwrap_err();
    assert!(matches!(refused, PathsError::NotSwitchedOver), "{refused}");
    assert_eq!(
        refused.to_string(),
        "moa isn't switched over on this machine yet; moa switch does it, or try moa --sandbox"
    );
    // A folder by the flag's name isn't the flag.
    std::fs::create_dir_all(real.live_flag()).unwrap();
    assert!(real.check_live().is_err());
    std::fs::remove_dir(real.live_flag()).unwrap();
    std::fs::write(real.live_flag(), "/opt/moa/bin/moa\n").unwrap();
    assert!(real.check_live().is_ok());
    // The flag is the real home's: a sandbox rooted there is sandboxed all the same.
    assert!(vars(Some(home), None).unwrap().check_live().is_ok());
}

#[test]
fn read_config_is_none_when_missing_and_text_when_present() {
    let t = tmp();
    let x = Paths::with_root(t.path());
    assert_eq!(x.read_config().unwrap(), None);
    std::fs::create_dir_all(x.config_dir()).unwrap();
    std::fs::write(x.config_file(), "a = 1\n").unwrap();
    assert_eq!(x.read_config().unwrap().as_deref(), Some("a = 1\n"));
}

#[test]
fn private_dirs_are_made_0700_and_open_ones_tightened() {
    let t = tmp();
    let root = t.path();
    ensure_private_dir(&root.join("a/b")).unwrap();
    assert!(root.join("a").is_dir());
    let mode = std::fs::metadata(root.join("a/b"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    // idempotent
    ensure_private_dir(&root.join("a/b")).unwrap();

    let c = root.join("c");
    std::fs::create_dir(&c).unwrap();
    std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Ours and a real folder: only its mode was wrong, so it is closed to others.
    ensure_private_dir(&c).unwrap();
    let mode = std::fs::metadata(&c).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);

    let d = root.join("d");
    symlink(root.join("a/b"), &d).unwrap();
    let err = ensure_private_dir(&d).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("{} is a symlink; moa won't use it", d.display())
    );
}

#[test]
fn a_long_socket_path_falls_back_to_tmp() {
    let long = format!("/{}", "a".repeat(100));
    let x = Paths::from_vars(Some(long.clone().into()), None, 501).unwrap();
    let s = x.socket("default").unwrap();
    assert!(s.starts_with("/tmp/moa-501/") && s.to_str().unwrap().ends_with("-default.sock"));
    assert!(s.as_os_str().len() <= 103);
    let other = Paths::from_vars(Some(format!("{long}b").into()), None, 501).unwrap();
    assert_ne!(other.socket("default").unwrap(), s);
}

#[test]
fn the_limit_is_103_bytes() {
    // run/<b>.sock = root + "/.local/state/moa/run/" + "x" + ".sock"
    let tail = "/.local/state/moa/run/x.sock".len();
    let at = |len: usize| {
        let root = format!("/{}", "r".repeat(len - tail - 1));
        let x = Paths::from_vars(Some(root.clone().into()), None, 501).unwrap();
        (root, x.socket("x").unwrap())
    };
    let (root, s) = at(103);
    assert_eq!(s.as_os_str().len(), 103);
    assert!(s.starts_with(&root));
    let (_, s) = at(104);
    assert!(s.starts_with("/tmp/moa-501/"));
}

#[test]
fn a_fallback_that_is_still_too_long_is_refused() {
    // Under `/tmp`, only a long name can make the fallback too long.
    let x = Paths::from_vars(Some(format!("/{}", "a".repeat(100)).into()), None, 501).unwrap();
    assert_eq!(
        x.socket(&"b".repeat(80)).unwrap_err().to_string(),
        "that brain's name is too long; use a shorter one"
    );
}

#[test]
fn a_trailing_slash_does_not_hide_a_symlink() {
    let t = tmp();
    let real = t.path().join("real");
    ensure_private_dir(&real).unwrap();
    let link = t.path().join("link");
    symlink(&real, &link).unwrap();
    let slashed = format!("{}/", link.display());
    let err = ensure_private_dir(Path::new(&slashed)).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("{} is a symlink; moa won't use it", link.display())
    );
}

#[test]
fn a_dangling_symlink_is_refused_as_a_symlink() {
    let t = tmp();
    let link = t.path().join("dangling");
    symlink(t.path().join("nowhere"), &link).unwrap();
    let err = ensure_private_dir(&link).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("{} is a symlink; moa won't use it", link.display())
    );
}

/// Only a real folder is tightened: a link to an open folder is refused, and the folder it
/// points at is left as it was.
#[test]
fn a_symlink_to_an_open_folder_is_refused_and_not_tightened() {
    let t = tmp();
    let open = t.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    let link = t.path().join("link");
    symlink(&open, &link).unwrap();
    let err = ensure_private_dir(&link).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("{} is a symlink; moa won't use it", link.display())
    );
    let mode = std::fs::metadata(&open).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

#[test]
fn a_plain_file_is_refused_as_not_a_folder() {
    let t = tmp();
    let f = t.path().join("file");
    std::fs::write(&f, b"x").unwrap();
    let err = ensure_private_dir(&f).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("{} isn't a folder; moa won't use it", f.display())
    );
}

#[test]
fn an_empty_home_is_no_home() {
    assert_eq!(
        vars(None, Some("")).unwrap_err().to_string(),
        "can't tell your home folder: HOME isn't set"
    );
}

#[test]
fn tmux_socket_is_inside_the_root_when_sandboxed() {
    let x = vars(Some("/r"), None).unwrap();
    let s = x.tmux_socket("work").unwrap();
    assert_eq!(
        s,
        TmuxSocket::Path("/r/.local/state/moa/run/tmux-501/moa-work".into())
    );
    assert_eq!(
        s.args(),
        [
            std::ffi::OsString::from("-S"),
            "/r/.local/state/moa/run/tmux-501/moa-work".into()
        ]
    );
    assert_eq!(s.path(Some(Path::new("/x")), 1), s.path(None, 2));
    assert_eq!(
        x.tmux_conf("work"),
        Path::new("/r/.local/share/moa/work/tmux.conf")
    );
    assert_eq!(
        x.moa_tmux("work"),
        Path::new("/r/.local/share/moa/work/moa.tmux")
    );
}

/// L9: a sandbox's servers have the real names (`moa`, `moa-<b>`), in `tmux-<uid>` under its
/// own run folder: tmux's `-L <name>` with `TMUX_TMPDIR` set there (`tmux_tmpdir`) reaches the
/// same server. A root too long for that gets the hashed fallback.
#[test]
fn a_sandbox_names_its_servers_as_the_real_ones() {
    let x = vars(Some("/r"), None).unwrap();
    assert_eq!(
        x.tmux_socket("default").unwrap(),
        TmuxSocket::Path("/r/.local/state/moa/run/tmux-501/moa".into())
    );
    assert_eq!(
        x.tmux_socket("work").unwrap(),
        TmuxSocket::Path("/r/.local/state/moa/run/tmux-501/moa-work".into())
    );
    let dir = x.tmux_tmpdir().expect("a sandbox's tmux folder");
    assert_eq!(dir, Path::new("/r/.local/state/moa/run"));
    assert_eq!(dir, x.run_dir());
    for b in ["default", "work"] {
        assert_eq!(
            TmuxSocket::Name(server_name(b)).path(Some(&dir), 501),
            x.tmux_socket(b).unwrap().path(None, 501),
            "{b}"
        );
    }
    // A real home's servers are tmux's own: it names no folder for them.
    assert_eq!(vars(None, Some("/home/u")).unwrap().tmux_tmpdir(), None);

    // `<root>/.local/state/moa/run/tmux-work` would fit (103 bytes); the real name doesn't.
    let tail = "/.local/state/moa/run/tmux-work".len();
    let root = format!("/{}", "r".repeat(103 - tail - 1));
    let long = vars(Some(&root), None).unwrap();
    let Ok(TmuxSocket::Path(s)) = long.tmux_socket("work") else {
        panic!("no path socket")
    };
    let name = s.strip_prefix("/tmp/moa-501/").unwrap().to_str().unwrap();
    let (hash, rest) = name.split_at(8);
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    assert_eq!(rest, "-tmux-work");
    let other = vars(Some(&format!("{root}x")), None).unwrap();
    assert_ne!(other.tmux_socket("work").unwrap(), TmuxSocket::Path(s));
}

/// The names a real brain's server keeps (the spike's), checked without asking an
/// unsandboxed `Paths` for one: under the test runner that is refused (below).
#[test]
fn real_brains_keep_the_spike_names() {
    assert_eq!(server_name("default"), "moa");
    assert_eq!(server_name("work"), "moa-work");
    assert_eq!(
        TmuxSocket::Name(server_name("work")).args(),
        [std::ffi::OsString::from("-L"), "moa-work".into()]
    );
}

/// L8's tripwire, its other half: a /tmp home passes the home check, but its servers are
/// still the user's live `moa` and `moa-<b>`. Under the test runner an unsandboxed `Paths`,
/// even one the flag opens, names none; a sandboxed one still has its own.
#[test]
fn a_test_never_names_a_real_server() {
    assert!(
        std::env::var_os("NEXTEST").is_some(),
        "the tripwire keys off nextest's NEXTEST; run the tests with cargo nextest"
    );
    let t = tmp();
    let real = vars(None, Some(t.path().to_str().unwrap())).unwrap();
    std::fs::create_dir_all(real.state_dir()).unwrap();
    std::fs::write(real.live_flag(), "/opt/moa/bin/moa\n").unwrap();
    assert!(real.check_live().is_ok());
    for b in ["default", "work"] {
        let e = real.tmux_socket(b).unwrap_err();
        assert!(matches!(e, PathsError::ServerUnderTest), "{e}");
        assert_eq!(
            e.to_string(),
            "moa won't reach a terminal server by name under the test runner; give the test a \
             MOA_ROOT"
        );
    }
    let sandboxed = vars(Some(t.path().to_str().unwrap()), None).unwrap();
    assert!(matches!(
        sandboxed.tmux_socket("default"),
        Ok(TmuxSocket::Path(_))
    ));
}

#[test]
fn a_long_sandbox_socket_falls_back() {
    let long = format!("/{}", "a".repeat(100));
    let x = Paths::from_vars(Some(long.into()), None, 501).unwrap();
    let Ok(TmuxSocket::Path(s)) = x.tmux_socket("default") else {
        panic!("no path socket")
    };
    assert!(s.starts_with("/tmp/moa-501/") && s.to_str().unwrap().ends_with("-tmux-default"));
    assert!(s.as_os_str().len() <= 103);
    assert!(matches!(
        x.tmux_socket(&"b".repeat(80)),
        Err(PathsError::SocketTooLong)
    ));
}

#[test]
fn name_sockets_follow_tmux_tmpdir() {
    let s = TmuxSocket::Name("moa".into());
    assert_eq!(s.path(None, 501), Path::new("/tmp/tmux-501/moa"));
    assert_eq!(
        s.path(Some(Path::new("/x/y")), 7),
        Path::new("/x/y/tmux-7/moa")
    );
}

#[test]
fn io_errors_name_the_path() {
    let t = tmp();
    let f = t.path().join("file");
    std::fs::write(&f, b"x").unwrap();
    let under = f.join("sub");
    let err = ensure_private_dir(&under).unwrap_err();
    assert!(matches!(err, PathsError::Io(_)));
    assert!(
        err.to_string().contains(&under.display().to_string()),
        "{err}"
    );
}

#[test]
fn the_sandbox_lives_under_local_state() {
    assert_eq!(
        sandbox_root(Path::new("/home/u")),
        Path::new("/home/u/.local/state/moa-sandbox")
    );
}

#[test]
fn agent_dir_is_in_the_brain_dir() {
    let x = p("/r");
    assert_eq!(
        x.agent_dir("work"),
        Path::new("/r/.local/share/moa/work/agent")
    );
    assert_eq!(x.agent_dir("work"), x.brain_dir("work").join("agent"));
}

/// Set only in the child that `the_fallback_socket_ignores_tmpdir` runs.
const SOCKET_CHILD: &str = "MOA_TEST_SOCKET_CHILD";

/// In the child only (it is run with `--ignored`): prints the default brain's socket as
/// `from_env` finds it.
#[test]
#[ignore = "the child of the_fallback_socket_ignores_tmpdir"]
fn print_the_socket_from_env() {
    if std::env::var_os(SOCKET_CHILD).is_some() {
        let s = Paths::from_env().unwrap().socket("default").unwrap();
        println!("socket={}", s.display());
    }
}

/// L11: the fallback is `/tmp/moa-<uid>/`, whatever `TMPDIR` says, so a daemon started by
/// launchd (with its own `TMPDIR`), a client and a hook all find the same socket.
#[test]
fn the_fallback_socket_ignores_tmpdir() {
    let long = format!("/tmp/{}", "a".repeat(100));
    let x = Paths::from_vars(Some(long.clone().into()), None, 501).unwrap();
    let s = x.socket("default").unwrap();
    let name = s.strip_prefix("/tmp/moa-501/").unwrap().to_str().unwrap();
    let (hash, rest) = name.split_at(8);
    assert!(hash.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    assert_eq!(rest, "-default.sock");

    let from_env = |tmpdir: Option<&str>| {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "print_the_socket_from_env", "--nocapture"])
            .args(["--ignored", "--test-threads=1"])
            .env(SOCKET_CHILD, "1")
            .env("MOA_ROOT", &long)
            .env_remove("TMPDIR");
        if let Some(t) = tmpdir {
            cmd.env("TMPDIR", t);
        }
        let o = cmd.output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        out.lines()
            // libtest prints the test's name on the same line first.
            .find_map(|l| l.split_once("socket=").map(|(_, s)| s))
            .unwrap_or_else(|| panic!("no socket line: {out}"))
            .to_string()
    };
    let unset = from_env(None);
    assert!(unset.starts_with("/tmp/moa-"), "{unset}");
    assert!(unset.ends_with("-default.sock"), "{unset}");
    for t in ["/var/folders/xy/T/", "/t", "relative"] {
        assert_eq!(from_env(Some(t)), unset, "TMPDIR={t}");
    }
}
