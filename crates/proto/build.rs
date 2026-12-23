//! The version text shared by the daemon, the CLI and the app: `EIGHTBITDO4LINUX_VERSION`.
//!
//! A build from a git checkout is a development build, `0.1.5-dev (fc4d272)`, with `modified` if
//! the sources differ from that commit. The plain version is for releases:
//! - `EIGHTBITDO4LINUX_RELEASE=1` in the environment (release.yml, also its dry run),
//! - no `.git` in the workspace root (a source archive),
//! - an unmodified checkout of the tag of this version.

use std::path::Path;
use std::process::Command;

const RELEASE_ENV: &str = "EIGHTBITDO4LINUX_RELEASE";
/// What ends up in the binaries, relative to the workspace root.
const SOURCES: [&str; 3] = ["crates", "Cargo.toml", "Cargo.lock"];

fn main() {
    // Relative to the package, where cargo runs this: with a target directory shared by several
    // checkouts, cargo reuses this script and its results, which must not point to the other one.
    let root = Path::new("../..");
    let release = std::env::var_os(RELEASE_ENV).is_some_and(|v| !v.is_empty());
    println!("cargo:rustc-env=EIGHTBITDO4LINUX_VERSION={}", version(root, env!("CARGO_PKG_VERSION"), release));
    println!("cargo:rerun-if-env-changed={RELEASE_ENV}");
    println!("cargo:rerun-if-changed=build.rs");
    if release {
        return;
    }
    // Without `.git` as well: a checkout that shares the target directory may be built next.
    for s in SOURCES {
        println!("cargo:rerun-if-changed={}", root.join(s).display());
    }
    if root.join(".git").exists() {
        // A file in a worktree, whose reflog has an absolute path; the directory changes all the time.
        if root.join(".git").is_file() {
            println!("cargo:rerun-if-changed=../../.git");
        }
        // Grows with every commit, checkout and reset, in a worktree as well. Without a reflog the
        // path does not exist, and cargo then runs this script every time.
        if let Some(log) = git(root, &["rev-parse", "--git-path", "logs/HEAD"]) {
            println!("cargo:rerun-if-changed={}", root.join(log).display());
        }
        // A tag set or deleted on the commit that is already built. The directory, as the tag itself
        // is usually missing, and a missing path would run this script every time.
        for tags in ["refs/tags", "packed-refs"] {
            let path = git(root, &["rev-parse", "--git-path", tags]).map(|p| root.join(p));
            if let Some(path) = path.filter(|p| p.exists()) {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
}

pub fn version(root: &Path, package: &str, release: bool) -> String {
    if release || !root.join(".git").exists() {
        return package.to_owned();
    }
    // Without git, or if it refuses the checkout, the commit is unknown; it still is no release.
    let Some(commit) = git(root, &["rev-parse", "--short=7", "HEAD"]) else {
        return format!("{package}-dev");
    };
    let mut status = vec!["status", "--porcelain", "--untracked-files=no", "--"];
    status.extend(SOURCES);
    let modified = git(root, &status).is_none_or(|s| !s.is_empty());
    let tag = format!("v{package}");
    if modified {
        format!("{package}-dev ({commit}, modified)")
    } else if git(root, &["tag", "--points-at", "HEAD"]).is_some_and(|t| t.lines().any(|l| l == tag)) {
        package.to_owned()
    } else {
        format!("{package}-dev ({commit})")
    }
}

/// Only ever asks the repository at `root`: neither one further up nor one from the environment
/// (git sets these variables for hooks).
fn git(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(root)
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_COMMON_DIR")
        .args(["--no-optional-locks", "--git-dir=.git", "--work-tree=."])
        .args(args)
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
