//! The repositories the new-worktree popup offers: a walk down from the brain's folders for
//! every folder holding a `.git`, and each project folder's own repository. It reads folders
//! only, runs no git, and runs on a thread of its own, never in the panel's loop.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use moa_platform::canonical;
use moa_view::views::worktree::Repos;

/// How many folders below each root the walk looks.
pub const DEPTH: usize = 3;

/// The folder a walk never goes into, beside hidden ones.
const SKIPPED: &str = "node_modules";

/// Whether `folder` holds a `.git`: a folder (a checkout) or a file (a worktree's).
fn holds_git(folder: &Path) -> bool {
    folder.join(".git").symlink_metadata().is_ok()
}

/// Every folder holding a `.git`, from each root down to `depth` folders below it; canonical,
/// sorted, without duplicates. It doesn't look inside a repository, a hidden folder or
/// `node_modules`, follows no link, and skips a root that isn't there and a folder it can't
/// read.
pub fn find(roots: &[PathBuf], depth: usize) -> Vec<PathBuf> {
    let mut found = BTreeSet::new();
    for root in roots {
        // Made canonical once: what is under it then is, as no link is followed.
        if let Ok(root) = fs::canonicalize(root) {
            walk(&root, depth, &mut found);
        }
    }
    found.into_iter().collect()
}

/// [`find`] under `folder`, `left` folders deep.
fn walk(folder: &Path, left: usize, found: &mut BTreeSet<PathBuf>) {
    if holds_git(folder) {
        found.insert(folder.to_path_buf());
        return;
    }
    if left == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name == SKIPPED {
            continue;
        }
        // The entry's own type: a link is never followed.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&entry.path(), left - 1, found);
        }
    }
}

/// The repository `folder` is in: the nearest folder at or above it (made canonical) holding
/// a `.git`.
pub fn root_of(folder: &Path) -> Option<PathBuf> {
    canonical(folder)
        .ancestors()
        .find(|f| holds_git(f))
        .map(Path::to_path_buf)
}

/// What the walk is asked: the brain's folders, to search; and the projects' folders, to
/// find the repository and the canonical form of.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Scan {
    pub roots: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
}

impl Scan {
    /// The walk, here and now: what the popup's loop runs on a thread ([`walk_off`]).
    pub fn run(self) -> Repos {
        let found = find(&self.roots, DEPTH);
        let canonical = self
            .folders
            .iter()
            .map(|f| (f.clone(), canonical(f)))
            .collect();
        let roots = self
            .folders
            .into_iter()
            .map(|f| {
                let root = root_of(&f);
                (f, root)
            })
            .collect();
        Repos {
            found,
            roots,
            canonical,
        }
    }
}

/// Runs `scan` on a thread of its own; `done` hears what it found.
pub fn walk_off(scan: Scan, done: impl FnOnce(Repos) + Send + 'static) {
    thread::spawn(move || done(scan.run()));
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;

    /// A fresh folder under `/tmp`, canonical (on macOS `/tmp` is a symlink).
    fn temp() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("moa-repos")
            .tempdir_in("/tmp")
            .unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        (dir, root)
    }

    /// `rel` under `root` made a repository by hand: a `.git` folder in it.
    fn repo(root: &Path, rel: &str) -> PathBuf {
        let dir = root.join(rel);
        fs::create_dir_all(dir.join(".git")).unwrap();
        dir
    }

    #[test]
    fn it_finds_repositories_down_to_the_depth_and_not_past_it() {
        let (_dir, root) = temp();
        let one = repo(&root, "a");
        let three = repo(&root, "b/c/d");
        repo(&root, "e/f/g/h");
        fs::create_dir_all(root.join("plain/folder")).unwrap();
        assert_eq!(
            find(std::slice::from_ref(&root), DEPTH),
            [one.clone(), three]
        );
        assert_eq!(find(std::slice::from_ref(&root), 1), [one]);
        assert_eq!(DEPTH, 3);
    }

    #[test]
    fn it_doesnt_look_inside_a_repository_a_hidden_folder_or_node_modules() {
        let (_dir, root) = temp();
        let outer = repo(&root, "outer");
        repo(&root, "outer/inner");
        repo(&root, ".hidden/x");
        repo(&root, "node_modules/x");
        repo(&root, "a/node_modules/x");
        // A link to a repository elsewhere isn't followed.
        let (_other, elsewhere) = temp();
        let target = repo(&elsewhere, "linked");
        std::os::unix::fs::symlink(&target, root.join("link")).unwrap();
        assert_eq!(find(&[root], DEPTH), [outer]);
    }

    #[test]
    fn a_worktrees_git_file_counts() {
        let (_dir, root) = temp();
        let wt = root.join("wt");
        fs::create_dir_all(&wt).unwrap();
        fs::write(wt.join(".git"), "gitdir: /nowhere/.git/worktrees/wt\n").unwrap();
        assert_eq!(find(&[root], DEPTH), [wt]);
    }

    #[test]
    fn a_root_that_is_a_repository_is_found() {
        let (_dir, root) = temp();
        let top = repo(&root, "top");
        repo(&root, "top/sub");
        // Twice, by another spelling: found once, canonical.
        let again = root.join("top/../top");
        assert_eq!(find(&[top.clone(), again], DEPTH), [top]);
    }

    #[test]
    fn a_root_that_doesnt_exist_is_skipped() {
        let (_dir, root) = temp();
        let found = repo(&root, "a");
        let missing = root.join("missing");
        assert_eq!(find(&[missing, root], DEPTH), [found]);
        // A folder that can't be read is skipped, without a panic.
        let (_dir, root) = temp();
        let shut = root.join("shut");
        repo(&root, "shut/x");
        let open = repo(&root, "open");
        fs::set_permissions(&shut, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let got = find(std::slice::from_ref(&root), DEPTH);
        fs::set_permissions(&shut, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        assert!(got.contains(&open), "{got:?}");
    }

    #[test]
    fn root_of_finds_the_nearest_one_above() {
        let (_dir, root) = temp();
        let outer = repo(&root, "outer");
        let inner = repo(&root, "outer/pkgs/inner");
        fs::create_dir_all(inner.join("src/deep")).unwrap();
        fs::create_dir_all(outer.join("docs")).unwrap();
        assert_eq!(root_of(&inner.join("src/deep")), Some(inner.clone()));
        assert_eq!(root_of(&inner), Some(inner));
        assert_eq!(root_of(&outer.join("docs")), Some(outer.clone()));
        assert_eq!(root_of(&outer.join("pkgs")), Some(outer));
        fs::create_dir_all(root.join("plain")).unwrap();
        assert_eq!(root_of(&root.join("plain")), None);
    }
}
