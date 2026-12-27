//! Helpers shared by the tests in this binary.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

use tempfile::TempDir;
use wiki_core::RelativePath;
use wiki_core::git::Git;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_core::walk::Tree;

#[cfg(target_os = "linux")]
mod acl;
mod context;
mod fifo;
mod git;

#[cfg(target_os = "linux")]
pub(crate) use acl::default_acl;
pub(crate) use context::running;
pub(crate) use fifo::fifo;
pub(crate) use git::git;
pub(crate) use git::git_on;
pub(crate) use git::intercept_git;
pub(crate) use git::path;
pub(crate) use git::vars;

pub(crate) const CACHE: &str = ".wiki/cache";
pub(crate) const COUNTS: &str = ".wiki/cache/counts.json";

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;

/// Midnight UTC in Unix seconds, for fixtures created on January 1 and edited the next day.
pub(crate) const JAN_1_2026: i64 = 1_767_225_600;
pub(crate) const JAN_2_2026: i64 = JAN_1_2026 + 24 * 60 * 60;

/// Writes a fixture tree of relative paths and their literal contents.
pub(crate) fn files(root: &Path, files: &[(&str, &str)]) -> TestResult {
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("a fixture file has a parent"))?;
        fs::write(path, text)?;
    }
    Ok(())
}

/// A wiki with room beside it for a repository, sibling pages and link targets.
pub(crate) struct Wiki {
    pub(crate) dir: TempDir,
    pub(crate) root: PathBuf,
    pub(crate) settings: Settings,
    pub(crate) git: Git,
}

impl Wiki {
    /// Creates only the listed files so missing settings and indexes can be tested.
    pub(crate) fn new(entries: &[(&str, &str)]) -> TestResult<Self> {
        Self::named("wiki", entries)
    }

    /// Gives the root a specific name for path resolution.
    pub(crate) fn named(name: impl AsRef<Path>, entries: &[(&str, &str)]) -> TestResult<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?.join(name);
        fs::create_dir(&root)?;
        files(&root, entries)?;
        Ok(Self {
            dir,
            settings: Settings::new(root.clone(), Vec::new()),
            root,
            git: git(),
        })
    }

    /// Starts a fresh walk under this wiki's policy.
    pub(crate) fn listing(&self) -> Listing<'_> {
        Listing::new(
            self.root.clone(),
            PatternSource::Settings(&self.settings),
            &self.git,
        )
    }

    /// Captures the whole tree before a test changes a file on disk.
    pub(crate) fn tree(&self) -> TestResult<Tree> {
        Ok(self
            .listing()
            .walk(&RelativePath::root(), running())
            .result?)
    }
}
