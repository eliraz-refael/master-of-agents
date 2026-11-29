//! L8's tripwire (Review Focus 5's guard): under the test runner, `Paths::from_env` refuses a
//! home outside `/tmp`, so a test that forgot its root can never reach the real home now that
//! a flag file is all that stands before it. Its own binary: it sets the environment.

use moa_platform::{Paths, PathsError};

const UNDER_TEST: &str =
    "moa won't use a home outside /tmp under the test runner; give the test a /tmp root";

/// `from_env` with exactly these `MOA_ROOT` and `HOME`.
fn from_env(root: Option<&str>, home: Option<&str>) -> Result<Paths, PathsError> {
    #[allow(unsafe_code)] // roadmap P15: tests may set the env in a one-test binary
    // SAFETY: this test binary has exactly one test, so no other thread reads the env.
    unsafe {
        match root {
            Some(r) => std::env::set_var("MOA_ROOT", r),
            None => std::env::remove_var("MOA_ROOT"),
        }
        match home {
            Some(h) => std::env::set_var("HOME", h),
            None => std::env::remove_var("HOME"),
        }
    }
    Paths::from_env()
}

#[test]
fn the_real_home_is_out_of_reach_under_test() {
    assert!(
        std::env::var_os("NEXTEST").is_some(),
        "the tripwire keys off nextest's NEXTEST; run the tests with cargo nextest"
    );
    for (root, home) in [
        // A real home, a macOS temp folder, and look-alikes of /tmp.
        (None, Some("/Users/u")),
        (None, Some("/home/u")),
        (None, Some("/var/folders/xy/T/moa1")),
        (None, Some("/tmp")),
        (None, Some("/private/tmp")),
        (None, Some("/tmpx/u")),
        (None, Some("/tmp/../Users/u")),
        (None, Some("/private/tmp/../../Users/u")),
        // MOA_ROOT is the home that counts: a /tmp HOME doesn't let it elsewhere.
        (Some("/var/folders/xy/T/moa1"), Some("/tmp/x")),
        (Some("/Users/u/.local/state/moa-sandbox"), Some("/tmp/x")),
    ] {
        let e = from_env(root, home).unwrap_err();
        assert!(
            matches!(e, PathsError::UnderTest),
            "MOA_ROOT={root:?} HOME={home:?}: {e}"
        );
        assert_eq!(e.to_string(), UNDER_TEST);
    }
    for (root, home, want) in [
        (None, Some("/tmp/x"), "/tmp/x"),
        (None, Some("/private/tmp/x"), "/private/tmp/x"),
        (Some("/tmp/x"), Some("/Users/u"), "/tmp/x"),
        (Some("/private/tmp/x/y"), None, "/private/tmp/x/y"),
    ] {
        let p = from_env(root, home).unwrap_or_else(|e| panic!("{root:?} {home:?}: {e}"));
        assert_eq!(p.home(), std::path::Path::new(want));
    }
    // The tripwire comes after the usual checks, which still say what they say.
    assert!(matches!(
        from_env(Some("rel"), Some("/tmp/x")),
        Err(PathsError::RootNotAbsolute)
    ));
    assert!(matches!(from_env(None, None), Err(PathsError::NoHome)));
}
