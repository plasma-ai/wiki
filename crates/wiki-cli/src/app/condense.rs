//! Groups notices for `update`, `new` and `lint` in the order they arrive.
//!
//! Changes always get a count, with different wording for a preview.
//! A lone note keeps its diagnostic so the reader can see the affected
//! file. A group of notes gets a count and, when the suggested command
//! can list them, a hint. Each command's table selects the kinds to group.
//! Other notices always print individually.

use std::collections::HashMap;

use wiki_core::notice::Notice;
use wiki_pytext::path::diagnostic;

use crate::app::outcome::CommandError;
use crate::app::output::Label;
use crate::app::output::Line;
use crate::app::output::Output;
use crate::interrupt::Interrupt;

/// The line that closes a condensed run where a kind that changes no file
/// is counted, which says how to list what the count stands for.
pub(crate) const POINTER: &str = "Run with --full to list each line.";

/// The line that closes the condensed sweep of `new`, which takes no
/// `--full`, where a kind that changes no file is counted.
pub(crate) const CHECK_POINTER: &str = "Run `wiki update --check --full` to list each line.";

/// The line that closes `lint`'s condensed notes where a kind is counted.
const NOTE_POINTER: &str = "Run with --full to list each note.";

/// What a command prints on stderr of its run's notices, and whether it
/// ends there.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Said {
    /// The lines, in the order they print.
    pub(crate) lines: Vec<Line>,
    /// Whether the command ends once they are said, with no answer or
    /// count, since a signal has arrived
    /// ([`Interrupt::ends`](crate::interrupt::Interrupt::ends)).
    pub(crate) ended: bool,
}

impl Said {
    /// Prints the lines on stderr, and fails with
    /// [`CommandError::Interrupted`] where the command ends there.
    ///
    /// v1 meets a signal at its next step, so one that arrives while the
    /// lines print stops them at the next line and ends the command too,
    /// before its answer.
    pub(crate) fn print(
        &self,
        output: &mut Output,
        interrupt: &Interrupt,
    ) -> Result<(), CommandError> {
        for line in &self.lines {
            if !self.ended && interrupt.signal().is_some() {
                break;
            }
            output.line(line)?;
        }
        if self.ended || Interrupt::ends(interrupt.signal()) {
            return Err(CommandError::Interrupted);
        }
        Ok(())
    }

    /// Returns the text of each line, for a test of what a command says.
    #[cfg(test)]
    pub(crate) fn texts(&self) -> Vec<&str> {
        self.lines.iter().map(|line| line.text.as_str()).collect()
    }
}

/// How the notices of a kind with a row read once they are counted.
enum Row {
    /// A kind that changes a file, v1's row of `_UPDATE_CATEGORIES`.
    Change {
        /// The line of one notice, of a write.
        one: &'static str,
        /// The line of `{n}` notices, of a write.
        many: &'static str,
        /// The line of one notice, of a check.
        check_one: &'static str,
        /// The line of `{n}` notices, of a check.
        check_many: &'static str,
    },
    /// The line for `{n}` notices of a kind that changes no file.
    Note(&'static str),
}

/// Groups the notices of `update` or `new`, using preview text for a check.
/// A group needs no hint if the suggested command cannot list its notices.
pub(crate) fn condense(
    notices: &[Notice],
    pointer: &str,
    unlisted: impl Fn(&Notice) -> bool,
    check: bool,
) -> Vec<Line> {
    grouped_lines(notices, row, pointer, unlisted, check)
}

/// Groups lint notes and adds a hint when a count replaces individual notes.
pub(crate) fn condense_notes(notes: &[Notice]) -> Vec<Line> {
    grouped_lines(notes, note_row, NOTE_POINTER, |_| false, false)
}

/// Returns each group's line at its first notice, leaving other lines in place.
fn grouped_lines(
    notices: &[Notice],
    row: impl Fn(&Notice) -> Option<Row>,
    pointer: &str,
    unlisted: impl Fn(&Notice) -> bool,
    check: bool,
) -> Vec<Line> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for notice in notices {
        *counts.entry(notice.kind()).or_default() += 1;
    }

    let mut lines = Vec::new();
    let mut show_hint = false;
    for notice in notices {
        let Some(row) = row(notice) else {
            lines.push(Line::notice(notice));
            continue;
        };
        // Only the first notice of a group finds its count.
        let Some(count) = counts.remove(notice.kind()) else {
            continue;
        };
        // A change always gets a count line. A lone note keeps its diagnostic.
        let line = match row {
            Row::Change {
                one,
                many,
                check_one,
                check_many,
            } => {
                let (one, many) = if check {
                    (check_one, check_many)
                } else {
                    (one, many)
                };
                if count == 1 {
                    one.to_owned()
                } else {
                    many.replace("{n}", &count.to_string())
                }
            }
            Row::Note(_) if count == 1 => notice.diagnostic(),
            Row::Note(many) => {
                show_hint |= !unlisted(notice);
                many.replace("{n}", &count.to_string())
            }
        };
        lines.push(Line::of(notice, line));
    }
    if show_hint {
        lines.push(Line::new(Label::Hint, pointer));
    }
    lines
}

/// Returns the line of `{n}` notes of `note`'s kind, where `lint`'s table,
/// v1's `_LINT_NOTE_CATEGORIES`, has a row for it.
fn note_row(note: &Notice) -> Option<Row> {
    let many = match note {
        Notice::DescMissing { .. } => "{n} pages need a desc",
        Notice::DescLong { .. } => "{n} long descs",
        Notice::ContentEmpty { .. } => "{n} indexes have empty content",
        Notice::CrlfNotice { .. } => "{n} files have CRLF line endings; update will normalize",
        Notice::ContentControlCharacter { .. } => "{n} files have control characters in content",
        Notice::LinkStale { .. } => "{n} stale links",
        Notice::LinkFolderMissing { .. } => {
            "{n} links.external entries name no folder on this machine; links into them are not \
             checked"
        }
        Notice::PathUntrackable { .. } => {
            "{n} indexed paths this machine's git ignores; their rows ship where the files cannot"
        }
        Notice::IndexCreate { .. }
        | Notice::PageAdopt { .. }
        | Notice::Restamp { .. }
        | Notice::LinkAdd { .. }
        | Notice::LinkPrune { .. }
        | Notice::DescOverwrite { .. }
        | Notice::NameSkip { .. }
        | Notice::SymlinkSkip { .. }
        | Notice::ExcludeSkip { .. }
        | Notice::GitignoreSkip { .. }
        | Notice::GitFenceUnavailable
        | Notice::MergeDriverUnconfigured
        | Notice::PageMergeUnmapped
        | Notice::WriteSkip { .. }
        | Notice::ReadSkip { .. }
        | Notice::FrontmatterMalformed { .. }
        | Notice::IndexTruncated { .. }
        | Notice::IndexAmbiguous { .. }
        | Notice::IndexMarkerless { .. }
        | Notice::SettingsRestore { .. }
        | Notice::SettingsWarning { .. }
        | Notice::CacheRestore { .. }
        | Notice::TemporaryRetrievalIndex { .. }
        | Notice::ResolverNotice { .. } => return None,
    };
    Some(Row::Note(many))
}

/// Returns the diagnostic for `notice` during a check. As in v1's
/// `_check_line`, a change is pending. A skip or a warning applies
/// equally to a check and a write.
pub(crate) fn check_line(notice: &Notice) -> String {
    match notice {
        Notice::IndexCreate { path } => format!("Would create index: {}", diagnostic(path)),
        Notice::PageAdopt { path, title } => {
            let seeded = if title.as_deref().is_some_and(|title| !title.is_empty()) {
                " (would seed title: from its H1)"
            } else {
                ""
            };
            format!("Would adopt bare page: {}{seeded}", diagnostic(path))
        }
        Notice::Restamp { path } => {
            format!(
                "Would restamp {}: edited since its updated: stamp",
                diagnostic(path)
            )
        }
        Notice::LinkAdd {
            path,
            target,
            label,
        } => format!(
            "Would add link: [[{}|{}]] in {}",
            diagnostic(target),
            diagnostic(label),
            diagnostic(path)
        ),
        Notice::LinkPrune {
            path,
            target,
            label,
        } => format!(
            "Would prune link: [[{}|{}]] from {}",
            diagnostic(target),
            diagnostic(label),
            diagnostic(path)
        ),
        Notice::DescOverwrite {
            path,
            target,
            label,
            page,
        } => {
            // An overwrite built without its page names the target and the
            // `.md` it strips, as its description does.
            let page = match page.as_deref() {
                Some(page) if !page.is_empty() => page.to_owned(),
                _ => format!("{target}.md"),
            };
            format!(
                "Would overwrite desc: [[{}|{}]] in {} (the page frontmatter desc wins; edit it in {})",
                diagnostic(target),
                diagnostic(label),
                diagnostic(path),
                diagnostic(&page)
            )
        }
        notice => notice.diagnostic(),
    }
}

/// Returns whether `notice` is of a kind that changes a file, which a
/// write says it made.
pub(crate) fn changes_a_file(notice: &Notice) -> bool {
    matches!(row(notice), Some(Row::Change { .. }))
}

/// Returns the row of `notice`'s kind, where it has one.
fn row(notice: &Notice) -> Option<Row> {
    let row = match notice {
        Notice::IndexCreate { .. } => Row::Change {
            one: "Created 1 new index (fill in its desc)",
            many: "Created {n} new indexes (fill in their descs)",
            check_one: "Would create 1 new index",
            check_many: "Would create {n} new indexes",
        },
        Notice::PageAdopt { .. } => Row::Change {
            one: "Adopted 1 bare page (frontmatter added)",
            many: "Adopted {n} bare pages (frontmatter added)",
            check_one: "Would adopt 1 bare page",
            check_many: "Would adopt {n} bare pages",
        },
        Notice::Restamp { .. } => Row::Change {
            one: "Restamped 1 file edited since its stamp",
            many: "Restamped {n} files edited since their stamps",
            check_one: "Would restamp 1 file edited since its stamp",
            check_many: "Would restamp {n} files edited since their stamps",
        },
        Notice::LinkAdd { .. } => Row::Change {
            one: "Added 1 new link",
            many: "Added {n} new links",
            check_one: "Would add 1 new link",
            check_many: "Would add {n} new links",
        },
        Notice::LinkPrune { .. } => Row::Change {
            one: "Pruned 1 broken link",
            many: "Pruned {n} broken links",
            check_one: "Would prune 1 broken link",
            check_many: "Would prune {n} broken links",
        },
        Notice::DescOverwrite { .. } => Row::Change {
            one: "Overwrote 1 link desc (page frontmatter descs win)",
            many: "Overwrote {n} link descs (page frontmatter descs win)",
            check_one: "Would overwrite 1 link desc (page frontmatter descs win)",
            check_many: "Would overwrite {n} link descs (page frontmatter descs win)",
        },
        Notice::PathUntrackable { .. } => Row::Note(
            "{n} indexed paths this machine's git ignores; their rows ship where the files cannot",
        ),
        Notice::NameSkip { .. } => Row::Note("Skipped {n} invalid names"),
        Notice::WriteSkip { .. } => {
            Row::Note("Skipped {n} concurrently-edited files (re-run `wiki update`)")
        }
        Notice::FrontmatterMalformed { .. } => Row::Note("{n} files with malformed frontmatter"),
        Notice::IndexTruncated { .. } => {
            Row::Note("{n} empty or truncated indexes (restore from git or delete to rebuild)")
        }
        Notice::SymlinkSkip { .. }
        | Notice::ExcludeSkip { .. }
        | Notice::GitignoreSkip { .. }
        | Notice::GitFenceUnavailable
        | Notice::MergeDriverUnconfigured
        | Notice::PageMergeUnmapped
        | Notice::ReadSkip { .. }
        | Notice::IndexAmbiguous { .. }
        | Notice::IndexMarkerless { .. }
        | Notice::SettingsRestore { .. }
        | Notice::SettingsWarning { .. }
        | Notice::CacheRestore { .. }
        | Notice::TemporaryRetrievalIndex { .. }
        | Notice::DescMissing { .. }
        | Notice::DescLong { .. }
        | Notice::ContentEmpty { .. }
        | Notice::CrlfNotice { .. }
        | Notice::ContentControlCharacter { .. }
        | Notice::LinkStale { .. }
        | Notice::LinkFolderMissing { .. }
        | Notice::ResolverNotice { .. } => return None,
    };
    Some(row)
}

#[cfg(test)]
mod tests {
    use test_case::test_case;

    use super::*;

    /// Checks that interleaved changes and late edits keep each kind's first position and level.
    #[test_case(
        false,
        "Restamped 2 files edited since their stamps",
        "Created 1 new index (fill in its desc)" ;
        "write"
    )]
    #[test_case(
        true,
        "Would restamp 2 files edited since their stamps",
        "Would create 1 new index" ;
        "check"
    )]
    fn grouped_changes_keep_warnings_in_place(check: bool, restamps: &str, index: &str) {
        let notices = [
            Notice::Restamp {
                path: "a.md".to_owned(),
            },
            Notice::WriteSkip {
                path: "a.md".to_owned(),
            },
            Notice::NameSkip {
                path: "bad\nname.md".to_owned(),
                reason: "whitespace".to_owned(),
            },
            Notice::Restamp {
                path: "b.md".to_owned(),
            },
            Notice::IndexCreate {
                path: "new/_index.md".to_owned(),
            },
            Notice::WriteSkip {
                path: "b.md".to_owned(),
            },
        ];
        let lines = condense(&notices, POINTER, |_| false, check);
        assert_eq!(
            lines,
            [
                Line::new(Label::Plain, restamps),
                Line::new(
                    Label::Warning,
                    "Skipped 2 concurrently-edited files (re-run `wiki update`)"
                ),
                Line::new(
                    Label::Warning,
                    "Skipping 'bad\\nname.md': invalid name (whitespace)"
                ),
                Line::new(Label::Plain, index),
                Line::new(Label::Hint, "Run with --full to list each line."),
            ]
        );
    }

    /// Checks that grouped lint notes keep lone paths and unrelated warnings visible.
    #[test]
    fn condensed_notes_preserve_individual_diagnostics() {
        let notes = [
            Notice::DescMissing {
                path: "a.md".to_owned(),
            },
            Notice::SettingsWarning {
                path: ".wiki/settings.json".to_owned(),
                key: "extra".to_owned(),
                reason: "unused setting".to_owned(),
            },
            Notice::CrlfNotice {
                path: "b.md".to_owned(),
            },
            Notice::DescMissing {
                path: "b.md".to_owned(),
            },
            Notice::SettingsWarning {
                path: ".wiki/settings.json".to_owned(),
                key: "other".to_owned(),
                reason: "unknown key".to_owned(),
            },
        ];
        assert_eq!(
            condense_notes(&notes),
            [
                Line::new(Label::Plain, "2 pages need a desc"),
                Line::new(Label::Warning, ".wiki/settings.json: unused setting"),
                Line::new(
                    Label::Plain,
                    "b.md: CRLF line endings; update will normalize"
                ),
                Line::new(Label::Warning, ".wiki/settings.json: unknown key"),
                Line::new(Label::Hint, "Run with --full to list each note."),
            ]
        );
    }

    /// Checks that the preview quotes the link, label, index and suggested edit separately.
    #[test]
    fn a_description_warning_points_to_the_source_page() {
        for (page, shown) in [(None, "'p\\n.md'"), (Some("sub/p\t.md"), "'sub/p\\t.md'")] {
            let notice = Notice::DescOverwrite {
                path: "dir\n/_index.md".to_owned(),
                target: "p\n".to_owned(),
                label: "P\t".to_owned(),
                page: page.map(str::to_owned),
            };
            assert_eq!(
                check_line(&notice),
                format!(
                    "Would overwrite desc: [['p\\n'|'P\\t']] in 'dir\\n/_index.md' \
                     (the page frontmatter desc wins; edit it in {shown})"
                )
            );
        }
    }
}
