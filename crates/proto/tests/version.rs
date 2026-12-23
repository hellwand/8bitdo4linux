//! Which builds call themselves a release (build.rs), on throwaway git repositories.

#[path = "../build.rs"]
#[allow(dead_code)]
mod build;

use build::version;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("8bd-version-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Git sets these for hooks and `rebase --exec`; with them, these tests would write into the
/// developer's repository.
const GIT_ENV: [&str; 4] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR"];

fn git(dir: &Path, args: &[&str]) -> String {
    let id = ["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false"];
    let hooks = ["-c", "core.hooksPath=/dev/null", "-c", "tag.gpgsign=false"];
    let mut cmd = Command::new("git");
    for var in GIT_ENV {
        cmd.env_remove(var);
    }
    let out = cmd.current_dir(dir).args(id).args(hooks).args(args).output().expect("git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn sources(dir: &Path) {
    std::fs::create_dir_all(dir.join("crates")).unwrap();
    std::fs::write(dir.join("crates/a.rs"), "one").unwrap();
    std::fs::write(dir.join("README.md"), "one").unwrap();
}

fn repo(dir: &Path) {
    sources(dir);
    git(dir, &["init", "-q"]);
    commit(dir);
}

fn commit(dir: &Path) -> String {
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "c"]);
    git(dir, &["rev-parse", "--short=7", "HEAD"])
}

/// Not even git itself is there in a minimal package build, which runs these tests as well.
fn no_git() -> bool {
    let missing = Command::new("git").arg("--version").output().is_err();
    if missing {
        eprintln!("skipped: git is not installed");
    }
    missing
}

#[test]
fn a_checkout_names_its_commit_and_edits() {
    if no_git() {
        return;
    }
    let d = Dir::new("checkout");
    repo(&d.0);
    let c = commit(&d.0);
    assert_eq!(version(&d.0, "1.2.3", false), format!("1.2.3-dev ({c})"));
    // Not part of the binaries.
    std::fs::write(d.0.join("README.md"), "two").unwrap();
    assert_eq!(version(&d.0, "1.2.3", false), format!("1.2.3-dev ({c})"));
    std::fs::write(d.0.join("crates/a.rs"), "two").unwrap();
    assert_eq!(version(&d.0, "1.2.3", false), format!("1.2.3-dev ({c}, modified)"));
    // The release workflow decides itself: its dry run builds a branch.
    assert_eq!(version(&d.0, "1.2.3", true), "1.2.3");
}

#[test]
fn only_the_unmodified_tag_of_this_version_is_a_release() {
    if no_git() {
        return;
    }
    let d = Dir::new("tag");
    repo(&d.0);
    let c = commit(&d.0);
    git(&d.0, &["tag", "v1.2.2"]);
    git(&d.0, &["tag", "v1.2.3-rc.1"]);
    assert_eq!(version(&d.0, "1.2.3", false), format!("1.2.3-dev ({c})"));
    git(&d.0, &["tag", "v1.2.3"]);
    assert_eq!(version(&d.0, "1.2.3", false), "1.2.3");
    std::fs::write(d.0.join("crates/a.rs"), "two").unwrap();
    assert_eq!(version(&d.0, "1.2.3", false), format!("1.2.3-dev ({c}, modified)"));
}

#[test]
fn an_archive_inside_another_repository_is_a_release() {
    if no_git() {
        return;
    }
    let d = Dir::new("outer");
    repo(&d.0);
    let archive = d.0.join("8bitdo4linux-1.2.3");
    sources(&archive);
    assert_eq!(version(&archive, "1.2.3", false), "1.2.3");
    // Nor is the outer commit taken for its own if its `.git` is unusable.
    std::fs::create_dir(archive.join(".git")).unwrap();
    assert_eq!(version(&archive, "1.2.3", false), "1.2.3-dev");
}

#[test]
fn a_worktree_names_its_own_commit() {
    if no_git() {
        return;
    }
    let d = Dir::new("worktree");
    let main = d.0.join("main");
    std::fs::create_dir(&main).unwrap();
    repo(&main);
    git(&main, &["worktree", "add", "-q", "-b", "topic", "../topic"]);
    let topic = d.0.join("topic");
    std::fs::write(topic.join("crates/a.rs"), "two").unwrap();
    let c = commit(&topic);
    assert!(topic.join(".git").is_file());
    assert_eq!(version(&topic, "1.2.3", false), format!("1.2.3-dev ({c})"));
}
