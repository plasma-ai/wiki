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
    use std::slice;

    use super::*;

    /// Holds no notice unlisted: the pointer's command lists every one.
    fn all_listed(_: &Notice) -> bool {
        false
    }

    /// Returns the text of each of `lines`.
    fn texts(lines: Vec<Line>) -> Vec<String> {
        lines.into_iter().map(|line| line.text).collect()
    }

    /// Returns a notice that a check prunes the row `target` from the root's
    /// index.
    fn prune(target: &str) -> Notice {
        Notice::LinkPrune {
            path: "_index.md".to_owned(),
            target: target.to_owned(),
            label: target.to_owned(),
        }
    }

    /// Returns a notice that the page `path` is skipped for its name.
    fn skip(path: &str) -> Notice {
        Notice::NameSkip {
            path: path.to_owned(),
            reason: "spaces".to_owned(),
        }
    }

    /// Checks that a kind that changes a file is always one count line, at
    /// its first notice's place, worded for a check or a write; that a lone
    /// notice of a kind that changes no file prints as it is; and that a
    /// notice of any other kind keeps its own place.
    #[test]
    fn a_change_is_always_counted_and_a_lone_note_is_not() {
        let notices = [
            Notice::GitFenceUnavailable,
            prune("a"),
            skip("b c.md"),
            prune("d"),
            Notice::SettingsRestore {
                path: ".wiki/settings.json".to_owned(),
            },
        ];
        assert_eq!(
            texts(condense(&notices, POINTER, all_listed, true)),
            [
                Notice::GitFenceUnavailable.description(),
                "Would prune 2 broken links".to_owned(),
                "Skipping b c.md: invalid name (spaces)".to_owned(),
                "Restored missing .wiki/settings.json ({} -- all defaults)".to_owned(),
            ]
        );
        assert_eq!(
            texts(condense(&notices[1..2], POINTER, all_listed, false)),
            ["Pruned 1 broken link"]
        );
    }

    /// Checks that each line takes the label of its kind, a warning for a
    /// kind v1 logs as one, and that the closing line is a hint.
    #[test]
    fn a_line_takes_the_label_of_its_kind() {
        let notices = [skip("a b.md"), prune("x"), skip("c d.md")];
        let labels: Vec<Label> = condense(&notices, POINTER, all_listed, false)
            .into_iter()
            .map(|line| line.label)
            .collect();
        assert_eq!(labels, [Label::Warning, Label::Plain, Label::Hint]);
    }

    /// Checks that two notes of a kind that changes no file count into its
    /// line, and that the closing line then says how to list them.
    #[test]
    fn repeated_notes_are_counted_and_the_pointer_closes_the_run() {
        let notices = [skip("a b.md"), prune("x"), skip("c d.md")];
        assert_eq!(
            texts(condense(&notices, POINTER, all_listed, true)),
            [
                "Skipped 2 invalid names",
                "Would prune 1 broken link",
                POINTER
            ]
        );
    }

    /// Checks that a count line of a kind the pointer's command never lists
    /// draws no closing line, and that another counted kind still does.
    #[test]
    fn an_unlisted_kind_draws_no_pointer() {
        let skipped = || Notice::WriteSkip {
            path: "a.md".to_owned(),
        };
        let unlisted = |notice: &Notice| matches!(notice, Notice::WriteSkip { .. });
        let notices = [skipped(), skipped()];
        assert_eq!(
            texts(condense(&notices, CHECK_POINTER, unlisted, false)),
            ["Skipped 2 concurrently-edited files (re-run `wiki update`)"]
        );
        let notices = [skipped(), skip("a b.md"), skipped(), skip("c d.md")];
        assert_eq!(
            texts(condense(&notices, CHECK_POINTER, unlisted, false)),
            [
                "Skipped 2 concurrently-edited files (re-run `wiki update`)",
                "Skipped 2 invalid names",
                CHECK_POINTER,
            ]
        );
    }

    /// Checks the count line of each kind with a row, of two notices, in a
    /// check and in a write: a kind that changes no file has one line for
    /// both.
    #[test]
    fn each_kind_counts_into_its_own_line() {
        let path = || "a.md".to_owned();
        let row = || ("_index.md".to_owned(), "a".to_owned(), "a".to_owned());
        let cases = [
            (
                Notice::IndexCreate { path: path() },
                "Would create 2 new indexes",
                "Created 2 new indexes (fill in their descs)",
            ),
            (
                Notice::PageAdopt {
                    path: path(),
                    title: None,
                },
                "Would adopt 2 bare pages",
                "Adopted 2 bare pages (frontmatter added)",
            ),
            (
                Notice::Restamp { path: path() },
                "Would restamp 2 files edited since their stamps",
                "Restamped 2 files edited since their stamps",
            ),
            (
                {
                    let (path, target, label) = row();
                    Notice::LinkAdd {
                        path,
                        target,
                        label,
                    }
                },
                "Would add 2 new links",
                "Added 2 new links",
            ),
            (
                prune("a"),
                "Would prune 2 broken links",
                "Pruned 2 broken links",
            ),
            (
                {
                    let (path, target, label) = row();
                    Notice::DescOverwrite {
                        path,
                        target,
                        label,
                        page: Some("a.md".to_owned()),
                    }
                },
                "Would overwrite 2 link descs (page frontmatter descs win)",
                "Overwrote 2 link descs (page frontmatter descs win)",
            ),
            (
                Notice::PathUntrackable {
                    path: path().into_bytes(),
                    source: b".gitignore".to_vec(),
                    line: 1,
                    pattern: b"a.md".to_vec(),
                },
                "2 indexed paths this machine's git ignores; their rows ship where the files cannot",
                "2 indexed paths this machine's git ignores; their rows ship where the files cannot",
            ),
            (
                skip("a b.md"),
                "Skipped 2 invalid names",
                "Skipped 2 invalid names",
            ),
            (
                Notice::WriteSkip { path: path() },
                "Skipped 2 concurrently-edited files (re-run `wiki update`)",
                "Skipped 2 concurrently-edited files (re-run `wiki update`)",
            ),
            (
                Notice::FrontmatterMalformed {
                    path: path(),
                    reason: "no closing ---".to_owned(),
                },
                "2 files with malformed frontmatter",
                "2 files with malformed frontmatter",
            ),
            (
                Notice::IndexTruncated { path: path() },
                "2 empty or truncated indexes (restore from git or delete to rebuild)",
                "2 empty or truncated indexes (restore from git or delete to rebuild)",
            ),
        ];
        for (notice, checked, written) in cases {
            let notices = [notice.clone(), notice];
            for (check, line) in [(true, checked), (false, written)] {
                let lines = texts(condense(&notices, POINTER, all_listed, check));
                assert_eq!(lines.first().map(String::as_str), Some(line));
            }
        }
    }

    /// Checks that a note of `lint` with a row counts into its line from
    /// two, at its first note's place, that a lone one prints as it is, that
    /// a note of a kind with no row keeps its own place, and that the closing
    /// line names `--full` only where a kind is counted.
    #[test]
    fn lints_notes_count_by_their_own_table() {
        let path = || "a.md".to_owned();
        let cases = [
            (Notice::DescMissing { path: path() }, "2 pages need a desc"),
            (
                Notice::DescLong {
                    path: path(),
                    length: 600,
                },
                "2 long descs",
            ),
            (
                Notice::ContentEmpty { path: path() },
                "2 indexes have empty content",
            ),
            (
                Notice::CrlfNotice { path: path() },
                "2 files have CRLF line endings; update will normalize",
            ),
            (
                Notice::ContentControlCharacter {
                    path: path(),
                    line: 1,
                    character: "U+000C".to_owned(),
                    count: 1,
                },
                "2 files have control characters in content",
            ),
            (
                Notice::LinkStale {
                    path: path(),
                    target: "b".to_owned(),
                    canonical: None,
                },
                "2 stale links",
            ),
            (
                Notice::LinkFolderMissing {
                    folder: "../b".to_owned(),
                },
                "2 links.external entries name no folder on this machine; links into them are \
                 not checked",
            ),
            (
                Notice::PathUntrackable {
                    path: path().into_bytes(),
                    source: b".gitignore".to_vec(),
                    line: 1,
                    pattern: b"a.md".to_vec(),
                },
                "2 indexed paths this machine's git ignores; their rows ship where the files \
                 cannot",
            ),
        ];
        for (note, line) in cases {
            assert_eq!(
                texts(condense_notes(slice::from_ref(&note))),
                [note.description()]
            );
            let notes = [
                note.clone(),
                Notice::GitFenceUnavailable,
                note,
                Notice::GitFenceUnavailable,
            ];
            assert_eq!(
                texts(condense_notes(&notes)),
                [
                    line.to_owned(),
                    Notice::GitFenceUnavailable.description(),
                    Notice::GitFenceUnavailable.description(),
                    NOTE_POINTER.to_owned(),
                ]
            );
        }
    }

    /// Checks the words of each change as a check prints it, and that any
    /// other notice keeps its description.
    #[test]
    fn a_check_words_each_change_as_pending() {
        let cases = [
            (
                Notice::IndexCreate {
                    path: "a/_index.md".to_owned(),
                },
                "Would create index: a/_index.md",
            ),
            (
                Notice::PageAdopt {
                    path: "a.md".to_owned(),
                    title: Some("A".to_owned()),
                },
                "Would adopt bare page: a.md (would seed title: from its H1)",
            ),
            (
                Notice::PageAdopt {
                    path: "a.md".to_owned(),
                    title: Some(String::new()),
                },
                "Would adopt bare page: a.md",
            ),
            (
                Notice::Restamp {
                    path: "a.md".to_owned(),
                },
                "Would restamp a.md: edited since its updated: stamp",
            ),
            (
                Notice::LinkAdd {
                    path: "_index.md".to_owned(),
                    target: "a".to_owned(),
                    label: "a".to_owned(),
                },
                "Would add link: [[a|a]] in _index.md",
            ),
            (prune("a"), "Would prune link: [[a|a]] from _index.md"),
            (
                Notice::DescOverwrite {
                    path: "_index.md".to_owned(),
                    target: "a".to_owned(),
                    label: "a".to_owned(),
                    page: None,
                },
                "Would overwrite desc: [[a|a]] in _index.md (the page frontmatter desc wins; edit it in a.md)",
            ),
            (
                Notice::DescOverwrite {
                    path: "_index.md".to_owned(),
                    target: "a".to_owned(),
                    label: "a".to_owned(),
                    page: Some("b/a.md".to_owned()),
                },
                "Would overwrite desc: [[a|a]] in _index.md (the page frontmatter desc wins; edit it in b/a.md)",
            ),
            (skip("a b.md"), "Skipping a b.md: invalid name (spaces)"),
        ];
        for (notice, line) in cases {
            assert_eq!(check_line(&notice), line);
        }
    }
}
