//! Build script: records the commit of the checkout the binary is built in.
//!
//! The commit is the build id, `WIKI_BUILD_ID`, and a build outside a checkout
//! has an empty one. The script reads git's files and never runs git, which
//! refuses a checkout that another user owns.

#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

/// The file in a git folder that packs the refs with no file of their own.
const PACKED_REFS: &str = "packed-refs";

#[expect(
    clippy::disallowed_methods,
    reason = "a build script takes its inputs from the variables cargo sets"
)]
fn main() {
    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .expect("cargo should set `CARGO_MANIFEST_DIR` for a build script");
    // NOTE: `.git` is looked for in the workspace root and nowhere above it. A
    // source archive unpacked inside another repository must not take that
    // repository's commit.
    let root = manifest_dir
        .ancestors()
        .nth(2)
        .expect("the crate should sit two levels below the workspace root");
    let checkout = Checkout::read(root);
    for path in &checkout.watched {
        println!("cargo::rerun-if-changed={}", path.display());
    }
    println!("cargo::rustc-env=WIKI_BUILD_ID={}", checkout.commit);
}

/// What a git folder says about the commit that is checked out.
#[derive(Default)]
struct Checkout {
    /// The commit `HEAD` names, or nothing when the folder names none.
    commit: String,
    /// The files and folders whose change can change the commit.
    watched: Vec<PathBuf>,
}

impl Checkout {
    /// Reads the commit `HEAD` names in the checkout at `root`.
    fn read(root: &Path) -> Self {
        let mut checkout = Self::default();
        // In a linked worktree `.git` is a file that names the worktree's
        // own git folder. It can change without a change to the old `HEAD`.
        let dot_git = root.join(".git");
        let git_dir = if dot_git.is_dir() {
            dot_git
        } else {
            let Some(pointer) = checkout.read_file(dot_git) else {
                return checkout;
            };
            let Some(target) = first_line(&pointer).strip_prefix("gitdir: ") else {
                return checkout;
            };
            root.join(target)
        };
        let Some(head) = checkout.read_file(git_dir.join("HEAD")) else {
            return checkout;
        };
        let head = first_line(&head);
        let Some(name) = head.strip_prefix("ref: ") else {
            // A detached `HEAD` holds the commit itself.
            checkout.commit = commit(head);
            return checkout;
        };
        if !name.starts_with("refs/") {
            return checkout;
        }
        // The git folder of a linked worktree names the shared folder in
        // its `commondir` file. Elsewhere it is the git folder itself.
        let common_dir = match checkout.read_file(git_dir.join("commondir")) {
            Some(pointer) => git_dir.join(first_line(&pointer)),
            None => git_dir,
        };
        let ref_file = common_dir.join(name);
        // NOTE: The ref's own file is read first, and the packed file only
        // when it is missing: once a later commit writes the ref's file, the
        // packed file still holds the old value.
        if let Some(value) = checkout.read_file(ref_file.clone()) {
            checkout.commit = commit(first_line(&value));
            return checkout;
        }
        if let Some(packed) = checkout.read_file(common_dir.join(PACKED_REFS)) {
            checkout.commit = packed_commit(&packed, name);
        }
        // NOTE: Cargo reruns a script on every build while a path it names is
        // missing, so the ref's missing file is never named. The nearest
        // folder above it is: the folder changes when the next commit writes
        // the file.
        if let Some(folder) = ref_file.ancestors().find(|path| path.is_dir()) {
            checkout.watched.push(folder.to_path_buf());
        }
        checkout
    }

    /// Asks cargo to rerun the script when any file it read changes.
    #[expect(
        clippy::disallowed_methods,
        reason = "git's files are read as git writes them, and no rule of a wiki covers them"
    )]
    fn read_file(&mut self, path: PathBuf) -> Option<String> {
        let value = fs::read_to_string(&path).ok()?;
        self.watched.push(path);
        Some(value)
    }
}

/// Returns the commit the packed refs hold for the ref `name`, or nothing.
fn packed_commit(packed: &str, name: &str) -> String {
    packed
        .split('\n')
        .filter_map(|line| line.split_once(' '))
        .find(|(_, packed_name)| *packed_name == name)
        .map(|(value, _)| commit(value))
        .unwrap_or_default()
}

/// Returns `value` when it is a commit id, and nothing otherwise.
///
/// A ref can also hold the name of another ref, which is no build id.
fn commit(value: &str) -> String {
    let is_id = matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if is_id {
        value.to_owned()
    } else {
        String::new()
    }
}

/// Returns `text` up to its first line break.
fn first_line(text: &str) -> &str {
    text.split('\n').next().unwrap_or(text)
}
