//! The notices of the engine: what an operation did, skipped or tolerated,
//! each kind with v1's words.
//!
//! An operation collects its notices in its [`Run`](crate::Run) and prints
//! none: the command line renders each, condenses them and routes them to a
//! stream. A notice's description is the text of its `lint --json` row.
//! Its diagnostic quotes the names it writes on stderr where needed.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use wiki_pytext::codec;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::path;
use wiki_pytext::repr;

/// The reason a malformed-frontmatter notice gives where its emitter names
/// none, v1's default: a block whose closing fence is missing.
pub const UNCLOSED: &str = "no closing ---";

/// The length past which `lint` notes a desc, as v1's notice names it.
pub(crate) const DESC_NOTE_CHARS: usize = 500;

/// One notice, of one of v1's kinds, with the fields of v1's event in v1's
/// order.
///
/// A path is the text v1 gives it, relative to the wiki's root where v1's
/// is. An optional field holds `None` where v1's event leaves it unset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// `update` created a missing index.
    IndexCreate {
        /// The index.
        path: String,
    },
    /// `update` gave a bare page its frontmatter.
    PageAdopt {
        /// The page.
        path: String,
        /// The title it seeded from the page's first heading, if any.
        title: Option<String>,
    },
    /// `update` stamped again a file edited since its `updated:` stamp.
    Restamp {
        /// The file.
        path: String,
    },
    /// `update` added a link row to an index.
    LinkAdd {
        /// The index.
        path: String,
        /// The row's target.
        target: String,
        /// The row's label.
        label: String,
    },
    /// `update` pruned a broken link row from an index.
    LinkPrune {
        /// The index.
        path: String,
        /// The row's target.
        target: String,
        /// The row's label.
        label: String,
    },
    /// `update` overwrote an index row's desc that differed from its page's.
    DescOverwrite {
        /// The index.
        path: String,
        /// The row's target.
        target: String,
        /// The row's label.
        label: String,
        /// The page whose desc wins, where the emitter names it.
        page: Option<String>,
    },
    /// `update` skipped an entry whose name the naming policy refuses.
    NameSkip {
        /// The entry.
        path: String,
        /// Why the policy refuses the name.
        reason: String,
    },
    /// An index row targets a symlinked file, which the walk skips.
    SymlinkSkip {
        /// The index.
        path: String,
        /// The row's target.
        target: String,
        /// The row's label.
        label: String,
    },
    /// An index row targets a path an exclude pattern removes.
    ExcludeSkip {
        /// The index.
        path: String,
        /// The row's target.
        target: String,
        /// The row's label.
        label: String,
        /// The pattern that removes the target.
        pattern: String,
    },
    /// An index row targets a path git ignores.
    GitignoreSkip {
        /// The index.
        path: String,
        /// The row's target.
        target: String,
        /// The row's label.
        label: String,
    },
    /// `git check-ignore` failed inside a repository, so the walk is not
    /// fenced.
    GitFenceUnavailable,
    /// The git of this machine ignores a path the wiki indexes.
    PathUntrackable {
        /// The path, as git gives it, which need not be UTF-8.
        path: Vec<u8>,
        /// The ignore file whose pattern matches it, as git gives it.
        source: Vec<u8>,
        /// The line of that pattern in the file, counted from 1.
        line: usize,
        /// The pattern, as git gives it: bytes that need not be UTF-8, which
        /// the line writes as the `repr` of the text Python decodes them to,
        /// and the row of `lint --json` as stderr writes that text.
        pattern: Vec<u8>,
    },
    /// `.gitattributes` maps `merge=wiki`, and no merge driver is
    /// configured.
    MergeDriverUnconfigured,
    /// `.gitattributes` maps indexes to `merge=wiki`, and not pages.
    PageMergeUnmapped,
    /// `update` skipped a write to a file another process changed.
    WriteSkip {
        /// The file.
        path: String,
    },
    /// `search` or `match` skipped a page it cannot read.
    ReadSkip {
        /// The page.
        path: String,
    },
    /// A page's frontmatter never closes, or is no mapping the repair can
    /// edit.
    FrontmatterMalformed {
        /// The page.
        path: String,
        /// What is wrong, [`UNCLOSED`] where the emitter names nothing else.
        reason: String,
    },
    /// An emptied or cut index is kept as it is.
    IndexTruncated {
        /// The index.
        path: String,
    },
    /// A thematic break makes the end of the listing unclear.
    IndexAmbiguous {
        /// The index.
        path: String,
    },
    /// `map` read an index that has no `***` delimiter.
    IndexMarkerless {
        /// The index.
        path: String,
    },
    /// A missing settings file was restored.
    SettingsRestore {
        /// The settings file.
        path: String,
    },
    /// The settings file holds a setting to no effect.
    SettingsWarning {
        /// The settings file.
        path: String,
        /// The key of the setting.
        key: String,
        /// Why it has no effect, in v1's words.
        reason: String,
    },
    /// A deleted cache folder was made again.
    CacheRestore {
        /// The cache folder.
        path: String,
    },
    /// A query uses a temporary passage index and cannot save it for reuse.
    TemporaryRetrievalIndex {
        /// The database file.
        path: String,
        /// Why the index needs attention and how to restore it.
        reason: String,
    },
    /// `lint` notes a desc that is a placeholder.
    DescMissing {
        /// The file.
        path: String,
    },
    /// `lint` notes a desc that is too long.
    DescLong {
        /// The file.
        path: String,
        /// The desc's length, in code points.
        length: usize,
    },
    /// `lint` notes an empty section of authored content.
    ContentEmpty {
        /// The file.
        path: String,
    },
    /// `lint` notes line ends that `update` will normalize.
    #[expect(
        clippy::enum_variant_names,
        reason = "a variant keeps the name of v1's event class"
    )]
    CrlfNotice {
        /// The file.
        path: String,
    },
    /// `lint` notes control characters in authored content.
    ContentControlCharacter {
        /// The file.
        path: String,
        /// The line of the first one, counted from 1.
        line: usize,
        /// The first one, as v1 names it.
        character: String,
        /// How many there are.
        count: usize,
    },
    /// `lint` notes a stale wikilink in authored content.
    LinkStale {
        /// The file.
        path: String,
        /// The link's target.
        target: String,
        /// The target to use instead, where there is one.
        canonical: Option<String>,
    },
    /// A `links.external` entry names no folder of this machine.
    LinkFolderMissing {
        /// The entry.
        folder: String,
    },
    /// A diagnostic of the resolution of a wiki's root, which v1's command
    /// line words whole.
    #[expect(
        clippy::enum_variant_names,
        reason = "a variant keeps the name of v1's event class"
    )]
    ResolverNotice {
        /// The line in the JSON report.
        text: String,
        /// The line on stderr, with unsafe names quoted.
        diagnostic: String,
    },
}

/// The level v1 logs a notice at: the default of its kind's hook, or of
/// its event where the kind has no hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// `logging.INFO`: what a run did, or a note of `lint`.
    Info,
    /// `logging.WARNING`: what a run skipped or tolerated.
    Warning,
}

/// A field of a notice, as its row of `lint --json` holds it.
enum Field<'a> {
    /// A text.
    Text(&'a str),
    /// Bytes that need not be UTF-8, written as stderr writes the text
    /// Python decodes them to.
    Bytes(&'a [u8]),
    /// A number.
    Count(usize),
}

impl Notice {
    /// Returns the name of the notice's kind, as `lint --json` writes it:
    /// v1's event class in snake case, without its `Event`.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::IndexCreate { .. } => "index_create",
            Self::PageAdopt { .. } => "page_adopt",
            Self::Restamp { .. } => "restamp",
            Self::LinkAdd { .. } => "link_add",
            Self::LinkPrune { .. } => "link_prune",
            Self::DescOverwrite { .. } => "desc_overwrite",
            Self::NameSkip { .. } => "name_skip",
            Self::SymlinkSkip { .. } => "symlink_skip",
            Self::ExcludeSkip { .. } => "exclude_skip",
            Self::GitignoreSkip { .. } => "gitignore_skip",
            Self::GitFenceUnavailable => "git_fence_unavailable",
            Self::PathUntrackable { .. } => "path_untrackable",
            Self::MergeDriverUnconfigured => "merge_driver_unconfigured",
            Self::PageMergeUnmapped => "page_merge_unmapped",
            Self::WriteSkip { .. } => "write_skip",
            Self::ReadSkip { .. } => "read_skip",
            Self::FrontmatterMalformed { .. } => "frontmatter_malformed",
            Self::IndexTruncated { .. } => "index_truncated",
            Self::IndexAmbiguous { .. } => "index_ambiguous",
            Self::IndexMarkerless { .. } => "index_markerless",
            Self::SettingsRestore { .. } => "settings_restore",
            Self::SettingsWarning { .. } => "settings_warning",
            Self::CacheRestore { .. } => "cache_restore",
            Self::TemporaryRetrievalIndex { .. } => "temporary_retrieval_index",
            Self::DescMissing { .. } => "desc_missing",
            Self::DescLong { .. } => "desc_long",
            Self::ContentEmpty { .. } => "content_empty",
            Self::CrlfNotice { .. } => "crlf_notice",
            Self::ContentControlCharacter { .. } => "content_control_character",
            Self::LinkStale { .. } => "link_stale",
            Self::LinkFolderMissing { .. } => "link_folder_missing",
            Self::ResolverNotice { .. } => "resolver_notice",
        }
    }

    /// Returns the level v1 logs the notice at.
    pub fn level(&self) -> Level {
        match self {
            Self::IndexCreate { .. }
            | Self::PageAdopt { .. }
            | Self::Restamp { .. }
            | Self::LinkAdd { .. }
            | Self::LinkPrune { .. }
            | Self::SettingsRestore { .. }
            | Self::CacheRestore { .. }
            | Self::DescMissing { .. }
            | Self::DescLong { .. }
            | Self::ContentEmpty { .. }
            | Self::CrlfNotice { .. }
            | Self::ContentControlCharacter { .. }
            | Self::LinkStale { .. } => Level::Info,
            Self::DescOverwrite { .. }
            | Self::NameSkip { .. }
            | Self::SymlinkSkip { .. }
            | Self::ExcludeSkip { .. }
            | Self::GitignoreSkip { .. }
            | Self::GitFenceUnavailable
            | Self::PathUntrackable { .. }
            | Self::MergeDriverUnconfigured
            | Self::PageMergeUnmapped
            | Self::WriteSkip { .. }
            | Self::ReadSkip { .. }
            | Self::FrontmatterMalformed { .. }
            | Self::IndexTruncated { .. }
            | Self::IndexAmbiguous { .. }
            | Self::IndexMarkerless { .. }
            | Self::SettingsWarning { .. }
            | Self::TemporaryRetrievalIndex { .. }
            | Self::LinkFolderMissing { .. }
            | Self::ResolverNotice { .. } => Level::Warning,
        }
    }

    /// Returns the description of the event for the JSON report.
    ///
    /// An optional text that is empty counts as unset where v1 tests it for
    /// truth, as the title of an adopted page and the canonical target of a
    /// stale link are.
    pub fn description(&self) -> String {
        self.render(false)
    }

    /// Returns the line for stderr, quoting names that could change the
    /// display. The JSON report keeps the original fields and description.
    pub fn diagnostic(&self) -> String {
        self.render(true)
    }

    /// Renders a notice for stderr or the JSON report.
    fn render(&self, diagnostic: bool) -> String {
        let show: fn(&str) -> Cow<'_, str> = if diagnostic {
            path::diagnostic
        } else {
            |text| Cow::Borrowed(text)
        };
        match self {
            Self::IndexCreate { path } => format!("New index: {} (fill in its desc)", show(path)),
            Self::PageAdopt { path, title } => {
                let seeded = if title.as_deref().is_some_and(|title| !title.is_empty()) {
                    "; title: seeded from its H1"
                } else {
                    ""
                };
                format!("Adopted bare page: {} (frontmatter added{seeded})", show(path))
            }
            Self::Restamp { path } => format!("Restamped {}: edited since its updated: stamp", show(path)),
            Self::LinkAdd {
                path,
                target,
                label,
            } => format!("New link: [[{}|{}]] in {}", show(target), show(label), show(path)),
            Self::LinkPrune {
                path,
                target,
                label,
            } => format!("Pruned link: [[{}|{}]] from {}", show(target), show(label), show(path)),
            Self::DescOverwrite {
                path,
                target,
                label,
                page,
            } => {
                // An event built without its page names the target and the
                // `.md` it strips.
                let page = match page.as_deref() {
                    Some(page) if !page.is_empty() => page.to_owned(),
                    _ => format!("{target}.md"),
                };
                format!(
                    "Overwrote desc: [[{}|{}]] in {} (the page frontmatter desc wins; edit it in {})",
                    show(target),
                    show(label),
                    show(path),
                    show(&page)
                )
            }
            Self::NameSkip { path, reason } => format!("Skipping {}: invalid name ({reason})", show(path)),
            Self::SymlinkSkip {
                path,
                target,
                label,
            } => format!(
                "Link targets a symlink: [[{}|{}]] in {} (symlinked files are not indexed)",
                show(target),
                show(label),
                show(path)
            ),
            Self::ExcludeSkip {
                path,
                target,
                label,
                pattern,
            } => format!(
                "Link targets an excluded path: [[{}|{}]] in {} (excluded by exclude.patterns {}; excluded paths are not indexed)",
                show(target),
                show(label),
                show(path),
                repr::py_repr(pattern)
            ),
            Self::GitignoreSkip {
                path,
                target,
                label,
            } => format!(
                "Link targets a gitignored path: [[{}|{}]] in {} (gitignored paths are not indexed)",
                show(target),
                show(label),
                show(path)
            ),
            Self::GitFenceUnavailable => "Gitignore fence unavailable: `git check-ignore` failed inside the enclosing repository (is git installed?); indexing proceeds unfenced, so paths the repository ignores are adopted".to_owned(),
            Self::PathUntrackable {
                path,
                source,
                line,
                pattern,
            } => {
                let show = |bytes: &[u8]| {
                    let name = Path::new(OsStr::from_bytes(bytes));
                    if diagnostic {
                        path::diagnostic(name).into_owned()
                    } else {
                        path::py_display(name)
                    }
                };
                format!(
                    "{}: indexed, but this machine's git ignores it ({}:{line} {}); its generated row ships where the file cannot, so every other clone reds on a broken link",
                    show(path),
                    show(source),
                    repr::py_repr_code_points(codec::decode_surrogateescape(pattern))
                )
            }
            Self::MergeDriverUnconfigured => ".gitattributes maps merge=wiki but merge.wiki.driver is not configured; run `wiki config` to register the driver (index and page merges fall back to a plain text merge until then)".to_owned(),
            Self::PageMergeUnmapped => ".gitattributes maps _index.md files to merge=wiki but not the wiki's pages; run `wiki config` to map them (pages merge as plain text, and conflict on their updated: lines, until then)".to_owned(),
            Self::WriteSkip { path } => {
                format!("Skipping {}: changed during update; re-run `wiki update`", show(path))
            }
            Self::ReadSkip { path } => format!("Skipping {}: unreadable, or not valid UTF-8", show(path)),
            Self::FrontmatterMalformed { path, reason } => {
                format!("Malformed frontmatter ({reason}) in {}", show(path))
            }
            Self::IndexTruncated { path } => format!(
                "Empty or truncated index (no frontmatter) in {}; restore it from git or delete it to rebuild",
                show(path)
            ),
            Self::IndexAmbiguous { path } => format!(
                "Ambiguous index delimiter in {}. Put *** after the listing. Remove stray rules or escape breaks in descriptions with a backslash",
                show(path)
            ),
            Self::IndexMarkerless { path } => {
                format!("{} is missing its *** delimiter; run `wiki update`", show(path))
            }
            Self::SettingsRestore { path } => format!("Restored missing {} ({{}} -- all defaults)", show(path)),
            Self::SettingsWarning { path, reason, .. } => format!("{}: {reason}", show(path)),
            Self::CacheRestore { path } => format!("Recreated {}/ (derived counts cache)", show(path)),
            Self::TemporaryRetrievalIndex { path, reason } => {
                format!("Using a temporary passage index because {} {reason}", show(path))
            }
            Self::DescMissing { path } => format!("{}: Needs desc", show(path)),
            Self::DescLong { path, length } => {
                format!("{}: Desc is {length} chars; keep descs under {DESC_NOTE_CHARS}", show(path))
            }
            Self::ContentEmpty { path } => format!("{}: Empty content", show(path)),
            Self::CrlfNotice { path } => format!("{}: CRLF line endings; update will normalize", show(path)),
            Self::ContentControlCharacter {
                path,
                line,
                character,
                count,
            } => {
                let mut description =
                    format!("{}: Control character in content (line {line}): {character}", show(path));
                if *count > 1 {
                    description.push_str(&format!(", the first of {count}"));
                }
                description
            }
            Self::LinkStale {
                path,
                target,
                canonical,
            } => {
                let mut description = format!("{}: Stale link [[{}]]", show(path), show(target));
                if let Some(canonical) = canonical.as_deref().filter(|canonical| !canonical.is_empty()) {
                    description.push_str(&format!(" (use [[{}]])", show(canonical)));
                }
                description
            }
            Self::LinkFolderMissing { folder } => format!(
                "links.external entry {} names no folder on this machine; links into it are not checked",
                repr::py_repr(folder)
            ),
            Self::ResolverNotice { text, diagnostic: line } => {
                if diagnostic { line.clone() } else { text.clone() }
            }
        }
    }

    /// Returns the note `lint --json` writes for the notice: its severity
    /// and its kind, each field that is set, in the order of v1's event,
    /// and its description as `text`.
    ///
    /// The row is v1's `dict`, so a key set twice keeps its first place and
    /// its last value: a resolver notice's own `text` field gives the key
    /// its place, and the description its value.
    pub fn row(&self) -> Value {
        let mut row = vec![
            ("severity".to_owned(), Value::Str("note".to_owned())),
            ("kind".to_owned(), Value::Str(self.kind().to_owned())),
        ];
        let mut set = |name: &str, value: Value| match row.iter_mut().find(|(key, _)| key == name) {
            Some((_, held)) => *held = value,
            None => row.push((name.to_owned(), value)),
        };
        for (name, field) in self.fields() {
            let value = match field {
                Field::Text(text) => Value::Str(text.to_owned()),
                Field::Bytes(bytes) => {
                    Value::Str(path::py_display(Path::new(OsStr::from_bytes(bytes))))
                }
                Field::Count(count) => Value::Int(Int::from(count)),
            };
            set(name, value);
        }
        set("text", Value::Str(self.description()));
        Value::Dict(row)
    }

    /// Returns each field of the notice that is set, by its name, in the
    /// order of v1's event.
    fn fields(&self) -> Vec<(&'static str, Field<'_>)> {
        let text = Field::Text;
        match self {
            Self::IndexCreate { path }
            | Self::Restamp { path }
            | Self::WriteSkip { path }
            | Self::ReadSkip { path }
            | Self::IndexTruncated { path }
            | Self::IndexAmbiguous { path }
            | Self::IndexMarkerless { path }
            | Self::SettingsRestore { path }
            | Self::CacheRestore { path }
            | Self::DescMissing { path }
            | Self::ContentEmpty { path }
            | Self::CrlfNotice { path } => vec![("path", text(path))],
            Self::PageAdopt { path, title } => {
                let mut fields = vec![("path", text(path))];
                fields.extend(title.as_deref().map(|title| ("title", text(title))));
                fields
            }
            Self::LinkAdd {
                path,
                target,
                label,
            }
            | Self::LinkPrune {
                path,
                target,
                label,
            }
            | Self::SymlinkSkip {
                path,
                target,
                label,
            }
            | Self::GitignoreSkip {
                path,
                target,
                label,
            } => vec![
                ("path", text(path)),
                ("target", text(target)),
                ("label", text(label)),
            ],
            Self::DescOverwrite {
                path,
                target,
                label,
                page,
            } => {
                let mut fields = vec![
                    ("path", text(path)),
                    ("target", text(target)),
                    ("label", text(label)),
                ];
                fields.extend(page.as_deref().map(|page| ("page", text(page))));
                fields
            }
            Self::NameSkip { path, reason }
            | Self::FrontmatterMalformed { path, reason }
            | Self::TemporaryRetrievalIndex { path, reason } => {
                vec![("path", text(path)), ("reason", text(reason))]
            }
            Self::ExcludeSkip {
                path,
                target,
                label,
                pattern,
            } => vec![
                ("path", text(path)),
                ("target", text(target)),
                ("label", text(label)),
                ("pattern", text(pattern)),
            ],
            Self::GitFenceUnavailable | Self::MergeDriverUnconfigured | Self::PageMergeUnmapped => {
                Vec::new()
            }
            Self::PathUntrackable {
                path,
                source,
                line,
                pattern,
            } => vec![
                ("path", Field::Bytes(path)),
                ("source", Field::Bytes(source)),
                ("line", Field::Count(*line)),
                ("pattern", Field::Bytes(pattern)),
            ],
            Self::SettingsWarning { path, key, reason } => vec![
                ("path", text(path)),
                ("key", text(key)),
                ("reason", text(reason)),
            ],
            Self::DescLong { path, length } => {
                vec![("path", text(path)), ("length", Field::Count(*length))]
            }
            Self::ContentControlCharacter {
                path,
                line,
                character,
                count,
            } => vec![
                ("path", text(path)),
                ("line", Field::Count(*line)),
                ("character", text(character)),
                ("count", Field::Count(*count)),
            ],
            Self::LinkStale {
                path,
                target,
                canonical,
            } => {
                let mut fields = vec![("path", text(path)), ("target", text(target))];
                fields.extend(
                    canonical
                        .as_deref()
                        .map(|canonical| ("canonical", text(canonical))),
                );
                fields
            }
            Self::LinkFolderMissing { folder } => vec![("folder", text(folder))],
            Self::ResolverNotice { text: line, .. } => vec![("text", text(line))],
        }
    }
}
