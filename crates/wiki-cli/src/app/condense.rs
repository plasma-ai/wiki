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

/// Samples the signal before formatting. A command already interrupted
/// prints its remaining diagnostics. A signal during formatting or output
/// stops the next line. Neither case prints a final result.
pub(crate) fn print(
    output: &mut Output,
    interrupt: &Interrupt,
    lines: impl FnOnce() -> Vec<Line>,
) -> Result<(), CommandError> {
    let interrupted = interrupt.signal().is_some();
    for line in lines() {
        if !interrupted && interrupt.signal().is_some() {
            return Err(CommandError::Interrupted);
        }
        output.line(&line)?;
    }
    if interrupted || interrupt.signal().is_some() {
        return Err(CommandError::Interrupted);
    }
    Ok(())
}

/// A stopped write may have published only part of its plan. Keep every
/// diagnostic in order but make no claims about which files changed.
pub(crate) fn reported(notices: &mut Vec<Notice>, stopped: bool) -> &[Notice] {
    if stopped {
        notices.retain(|notice| notice.changed_path().is_none());
    }
    notices
}

/// The command determines how to describe changes and list individual notes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Summary {
    New,
    Update,
    Check,
    Lint,
}

/// How the notices of a kind with a row read once they are counted.
enum Row {
    /// A file change, with separate wording for a preview.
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

/// Prints each group's count at its first notice, leaving other lines in place.
pub(crate) fn grouped(notices: &[Notice], summary: Summary) -> Vec<Line> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for notice in notices {
        *counts.entry(notice.kind()).or_default() += 1;
    }

    let row = if summary == Summary::Lint {
        note_row
    } else {
        change_row
    };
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
                let (one, many) = if summary == Summary::Check {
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
                // `new` suggests a check, which cannot reproduce a skipped write.
                show_hint |= summary != Summary::New || !matches!(notice, Notice::WriteSkip { .. });
                many.replace("{n}", &count.to_string())
            }
        };
        lines.push(Line::of(notice, line));
    }
    if show_hint {
        let hint = match summary {
            Summary::New => "Run `wiki update --check --full` to list each line.",
            Summary::Update | Summary::Check => "Run with --full to list each line.",
            Summary::Lint => "Run with --full to list each note.",
        };
        lines.push(Line::new(Label::Hint, hint));
    }
    lines
}

/// Groups only the notes counted by `lint`.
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
        _ => return None,
    };
    Some(Row::Note(many))
}

/// Describe pending changes in the future tense. Diagnostics stay literal.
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

/// Groups planned changes and skips for `new` and `update`.
fn change_row(notice: &Notice) -> Option<Row> {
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
        _ => return None,
    };
    Some(row)
}
