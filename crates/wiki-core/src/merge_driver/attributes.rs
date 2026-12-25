//! Appending merge rules without disturbing a checkout's existing attributes.

use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use wiki_pytext::path;
use wiki_pytext::text;

use crate::child::RunChildError;
use crate::context::Context;
use crate::filesystem;
use crate::git::Git;
use crate::merge_driver::MergeDriverError;

const ATTRIBUTES: &str = ".gitattributes";

/// A comment followed by its mapping.
type Block = [&'static str; 2];

/// The rules for one attributes file, with its path as seen from the wiki.
#[derive(Debug)]
pub(super) struct Attributes {
    path: PathBuf,
    shown: String,
    blocks: &'static [Block],
}

impl Attributes {
    pub(super) fn new(folder: &Path, levels_up: usize, blocks: &'static [Block]) -> Self {
        Self {
            path: folder.join(ATTRIBUTES),
            shown: format!("{}{ATTRIBUTES}", "../".repeat(levels_up)),
            blocks,
        }
    }

    /// Opens without waiting for a FIFO writer or following a symlink.
    /// A dangling symlink still occupies the name and must survive setup.
    pub(super) fn read(&self) -> Result<Option<Vec<u8>>, MergeDriverError> {
        let failed = |error| MergeDriverError::Read {
            path: self.path.clone(),
            error,
        };
        let not_file = || MergeDriverError::NotFile {
            shown: self.shown.clone(),
        };
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&self.path);
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            // Opening a socket fails with ENXIO on Linux or EOPNOTSUPP on macOS.
            Err(error) if matches!(error.raw_os_error(), Some(libc::ENXIO | libc::EOPNOTSUPP)) => {
                return Err(not_file());
            }
            // ELOOP can also mean a loop in a parent directory.
            Err(error)
                if error.raw_os_error() == Some(libc::ELOOP)
                    && fs::symlink_metadata(&self.path).is_ok_and(|meta| meta.is_symlink()) =>
            {
                return Err(MergeDriverError::Link {
                    shown: self.shown.clone(),
                });
            }
            Err(error) => return Err(failed(error)),
        };
        if !file.metadata().map_err(failed)?.is_file() {
            return Err(not_file());
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(failed)?;
        Ok(Some(bytes))
    }

    /// Appends missing blocks to a clean file or returns a warning for a skipped file.
    pub(super) fn append(
        &self,
        git: &Git,
        context: Context<'_>,
    ) -> Result<Option<String>, MergeDriverError> {
        let existing = self.read()?;
        let data = existing.as_deref().unwrap_or_default();
        // Decode only for matching. Invalid bytes cannot be line breaks
        // or part of an ASCII rule, and the write keeps them verbatim.
        let current = String::from_utf8_lossy(data);
        let mut missing = self.blocks.to_vec();
        for line in text::splitlines(&current) {
            missing.retain(|[_, mapping]| *mapping != line);
            if missing.is_empty() {
                return Ok(None);
            }
        }
        if let Some(warning) = self.check_status(git, existing.is_some(), &missing, context)? {
            return Ok(Some(warning));
        }

        let eol = if data.windows(2).any(|pair| pair == b"\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut text = data.to_vec();
        for block in missing {
            // Separate blocks by a blank line, finishing an unterminated
            // last line first.
            if !text.is_empty() {
                if !text.ends_with(b"\n") {
                    text.extend_from_slice(eol.as_bytes());
                }
                text.extend_from_slice(eol.as_bytes());
            }
            text.extend_from_slice(block.join(eol).as_bytes());
            text.extend_from_slice(eol.as_bytes());
        }
        // Recheck the original bytes after Git has run. A newly created
        // file must also win the race with setup.
        let written = if existing.is_none() {
            filesystem::write_new(&self.path, &text, context)?
        } else if self.read()? == existing {
            filesystem::write_atomic(&self.path, &text, context)?;
            true
        } else {
            false
        };
        Ok((!written).then(|| {
            format!(
                "Skipping {}: the file changed during setup.",
                path::diagnostic(&self.path)
            )
        }))
    }

    /// Returns a warning unless Git confirms setup can write the file.
    fn check_status(
        &self,
        git: &Git,
        exists: bool,
        missing: &[Block],
        context: Context<'_>,
    ) -> Result<Option<String>, RunChildError> {
        let skip = |reason: &str, advice: &str| {
            let mappings: Vec<_> = missing
                .iter()
                .map(|[_, mapping]| format!("'{mapping}'"))
                .collect();
            Some(format!(
                "Skipping {}: {reason}, so wiki did not add {}{advice}",
                path::diagnostic(&self.path),
                mappings.join(" and ")
            ))
        };

        // Avoid taking an index lock that can disrupt a concurrent add
        // or commit. Include untracked files even if Git ignores them.
        let folder = self.path.parent().unwrap_or(Path::new(""));
        let pathspec = format!("./{ATTRIBUTES}");
        let args = [
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
            "--",
            &pathspec,
        ];
        match git.read(folder, &args, context)?.as_deref() {
            None => return Ok(skip("git status failed", ".")),
            Some(b"") => {}
            Some(status) if status.starts_with(b"!! ") => return Ok(skip("git ignores it", ".")),
            Some(_) => {
                return Ok(skip(
                    "it has uncommitted changes",
                    "; commit the file, then run `wiki config`",
                ));
            }
        }

        // Status can miss a case alias or a path excluded from the checkout.
        // Require no index entry for a new file and H for one Git checks.
        let args = ["--no-optional-locks", "ls-files", "-v", "--", &pathspec];
        let expected: &[u8] = if exists { b"H .gitattributes" } else { b"" };
        if git.read(folder, &args, context)?.as_deref() != Some(expected) {
            return Ok(skip("git cannot confirm the file matches the index", "."));
        }
        Ok(None)
    }
}
