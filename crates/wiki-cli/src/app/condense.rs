//! The condensing of `update`'s notices, v1's `_condense` and `_check_line`
//! with the category tables they read, and of `lint`'s notes, v1's
//! `_condense_notes` with its table.
//!
//! A notice of a kind that changes a file counts into its kind's line,
//! worded for a write or for a check, which stands where the first notice
//! of the kind stood. A notice of a kind that changes no file is the only
//! record of what it names, so a lone one prints as it is and two or more
//! count into the kind's line, with a closing line that says how to list
//! them. A note of `lint` is condensed as such a notice is, by `lint`'s own
//! table. A notice of any other kind prints as it is, in its place.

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
    /// A kind that changes no file, v1's row of `_UPDATE_NOTE_CATEGORIES`:
    /// the line of `{n}` notices.
    Note(&'static str),
}

/// One kind's notices as they are counted: where its first stood, that
/// first notice, its kind's row, and how many there are.
struct Counted<'a, R> {
    position: usize,
    first: &'a Notice,
    row: R,
    count: usize,
}

/// Returns the lines `notices`, each in the order it was emitted, print as
/// once condensed, as v1's `_condense` gives them with `pointer` as the
/// closing line, in a check where `check` is set. A count line of a kind
/// whose notices `unlisted` holds draws no closing line: the pointer's
/// command never lists such a notice. A line takes the label of its kind,
/// and the closing line is a hint.
pub(crate) fn condense(
    notices: &[Notice],
    pointer: &str,
    unlisted: impl Fn(&Notice) -> bool,
    check: bool,
) -> Vec<Line> {
    // Count each kind and remember where its first notice stood.
    let mut counted: Vec<Counted<'_, Row>> = Vec::new();
    let mut lines: Vec<(usize, Line)> = Vec::new();
    for (position, notice) in notices.iter().enumerate() {
        let Some(row) = row(notice) else {
            lines.push((position, Line::notice(notice)));
            continue;
        };
        match counted
            .iter_mut()
            .find(|counted| counted.first.kind() == notice.kind())
        {
            Some(counted) => counted.count += 1,
            None => counted.push(Counted {
                position,
                first: notice,
                row,
                count: 1,
            }),
        }
    }
    // A kind that changes a file is always a count line; a lone notice of
    // any other keeps its own.
    let mut pointed = false;
    for Counted {
        position,
        first,
        row,
        count,
    } in counted
    {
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
            Row::Note(_) if count == 1 => first.diagnostic(),
            Row::Note(many) => {
                pointed |= !unlisted(first);
                many.replace("{n}", &count.to_string())
            }
        };
        lines.push((position, Line::of(first, line)));
    }
    if pointed {
        lines.push((notices.len(), Line::new(Label::Hint, pointer)));
    }
    lines.sort_unstable_by_key(|&(position, _)| position);
    lines.into_iter().map(|(_, line)| line).collect()
}

/// Returns the lines `notes`, each in the order it was emitted, print as
/// once condensed, as v1's `_condense_notes` gives them: a kind with a row
/// in `lint`'s table counts its notes into its row's line, which stands where
/// its first note stood, but a lone note, which prints as it is; a note of
/// any other kind prints as it is, in its place; and where a kind is
/// counted, a closing line says how to list each note. A line takes the
/// label of its kind, and the closing line is a hint.
pub(crate) fn condense_notes(notes: &[Notice]) -> Vec<Line> {
    // Count each kind and remember where its first note stood.
    let mut counted: Vec<Counted<'_, &str>> = Vec::new();
    let mut lines: Vec<(usize, Line)> = Vec::new();
    for (position, note) in notes.iter().enumerate() {
        let Some(many) = note_row(note) else {
            lines.push((position, Line::notice(note)));
            continue;
        };
        match counted
            .iter_mut()
            .find(|counted| counted.first.kind() == note.kind())
        {
            Some(counted) => counted.count += 1,
            None => counted.push(Counted {
                position,
                first: note,
                row: many,
                count: 1,
            }),
        }
    }
    let mut pointed = false;
    for Counted {
        position,
        first,
        row: many,
        count,
    } in counted
    {
        let line = if count == 1 {
            first.diagnostic()
        } else {
            pointed = true;
            many.replace("{n}", &count.to_string())
        };
        lines.push((position, Line::of(first, line)));
    }
    if pointed {
        lines.push((notes.len(), Line::new(Label::Hint, NOTE_POINTER)));
    }
    lines.sort_unstable_by_key(|&(position, _)| position);
    lines.into_iter().map(|(_, line)| line).collect()
}

/// Returns the line of `{n}` notes of `note`'s kind, where `lint`'s table,
/// v1's `_LINT_NOTE_CATEGORIES`, has a row for it.
fn note_row(note: &Notice) -> Option<&'static str> {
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
        | Notice::IndexMarkerless { .. }
        | Notice::SettingsRestore { .. }
        | Notice::SettingsWarning { .. }
        | Notice::CacheRestore { .. }
        | Notice::ResolverNotice { .. } => return None,
    };
    Some(many)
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
        | Notice::IndexMarkerless { .. }
        | Notice::SettingsRestore { .. }
        | Notice::SettingsWarning { .. }
        | Notice::CacheRestore { .. }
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
    use super::*;

    /// Checks that interleaved changes and late edits keep each kind's first position and level.
    #[test]
    fn grouped_changes_keep_warnings_in_place() {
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
            Notice::WriteSkip {
                path: "b.md".to_owned(),
            },
        ];
        let lines = condense(&notices, POINTER, |_| false, false);
        assert_eq!(
            lines,
            [
                Line::new(Label::Plain, "Restamped 2 files edited since their stamps"),
                Line::new(
                    Label::Warning,
                    "Skipped 2 concurrently-edited files (re-run `wiki update`)"
                ),
                Line::new(
                    Label::Warning,
                    "Skipping 'bad\\nname.md': invalid name (whitespace)"
                ),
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
