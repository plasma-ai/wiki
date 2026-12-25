//! Changes, warnings and lint notes in the order the engine reports them.
//!
//! A [`Run`](crate::Run) keeps the notices. The CLI uses their descriptions
//! for JSON and their diagnostics, with unsafe names quoted, for stderr.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use wiki_pytext::codec;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::path;
use wiki_pytext::repr;

use crate::walk::PAGE_SUFFIX;

/// Default reason for malformed frontmatter without a closing fence.
pub const UNCLOSED: &str = "no closing ---";

/// `lint` reports descriptions longer than this many Unicode code points.
pub(crate) const DESC_NOTE_CHARS: usize = 500;

/// A single event. Optional fields are omitted from the JSON report when unset.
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
        /// Why the setting has no effect.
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
        reason = "the variant matches the event name in JSON"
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
        /// The name of the first control character.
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
    /// A diagnostic from root discovery with separate JSON and terminal text.
    #[expect(
        clippy::enum_variant_names,
        reason = "the variant matches the event name in JSON"
    )]
    ResolverNotice {
        /// The line in the JSON report.
        text: String,
        /// The line on stderr, with unsafe names quoted.
        diagnostic: String,
    },
}

/// Severity on stderr. JSON reports all notices as notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// A status update or lint note.
    Info,
    /// An operation skipped or tolerated a problem.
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Description,
    Diagnostic,
    Preview,
}

/// How a notice appears in reports and which planned write it describes.
struct Report<'a> {
    kind: &'static str,
    level: Level,
    changed_path: Option<&'a str>,
}

impl Notice {
    /// Returns the event name used in `lint --json`.
    pub fn kind(&self) -> &'static str {
        self.report().kind
    }

    /// Returns the severity on stderr.
    pub fn level(&self) -> Level {
        self.report().level
    }

    /// Returns the planned file change this notice reports, if any.
    /// For a link edit this is the index containing the link.
    pub fn changed_path(&self) -> Option<&str> {
        self.report().changed_path
    }

    fn report(&self) -> Report<'_> {
        use Level::Info;
        use Level::Warning;

        let (kind, level, changed_path) = match self {
            Self::IndexCreate { path } => ("index_create", Info, Some(path.as_str())),
            Self::PageAdopt { path, .. } => ("page_adopt", Info, Some(path.as_str())),
            Self::Restamp { path } => ("restamp", Info, Some(path.as_str())),
            Self::LinkAdd { path, .. } => ("link_add", Info, Some(path.as_str())),
            Self::LinkPrune { path, .. } => ("link_prune", Info, Some(path.as_str())),
            Self::DescOverwrite { path, .. } => ("desc_overwrite", Warning, Some(path.as_str())),
            Self::NameSkip { .. } => ("name_skip", Warning, None),
            Self::SymlinkSkip { .. } => ("symlink_skip", Warning, None),
            Self::ExcludeSkip { .. } => ("exclude_skip", Warning, None),
            Self::GitignoreSkip { .. } => ("gitignore_skip", Warning, None),
            Self::GitFenceUnavailable => ("git_fence_unavailable", Warning, None),
            Self::PathUntrackable { .. } => ("path_untrackable", Warning, None),
            Self::MergeDriverUnconfigured => ("merge_driver_unconfigured", Warning, None),
            Self::PageMergeUnmapped => ("page_merge_unmapped", Warning, None),
            Self::WriteSkip { .. } => ("write_skip", Warning, None),
            Self::ReadSkip { .. } => ("read_skip", Warning, None),
            Self::FrontmatterMalformed { .. } => ("frontmatter_malformed", Warning, None),
            Self::IndexTruncated { .. } => ("index_truncated", Warning, None),
            Self::IndexAmbiguous { .. } => ("index_ambiguous", Warning, None),
            Self::IndexMarkerless { .. } => ("index_markerless", Warning, None),
            Self::SettingsRestore { .. } => ("settings_restore", Info, None),
            Self::SettingsWarning { .. } => ("settings_warning", Warning, None),
            Self::CacheRestore { .. } => ("cache_restore", Info, None),
            Self::TemporaryRetrievalIndex { .. } => ("temporary_retrieval_index", Warning, None),
            Self::DescMissing { .. } => ("desc_missing", Info, None),
            Self::DescLong { .. } => ("desc_long", Info, None),
            Self::ContentEmpty { .. } => ("content_empty", Info, None),
            Self::CrlfNotice { .. } => ("crlf_notice", Info, None),
            Self::ContentControlCharacter { .. } => ("content_control_character", Info, None),
            Self::LinkStale { .. } => ("link_stale", Info, None),
            Self::LinkFolderMissing { .. } => ("link_folder_missing", Warning, None),
            Self::ResolverNotice { .. } => ("resolver_notice", Warning, None),
        };
        Report {
            kind,
            level,
            changed_path,
        }
    }

    /// Returns the description for the JSON report. Empty titles and
    /// canonical link targets count as absent in the description.
    pub fn description(&self) -> String {
        self.render(Format::Description)
    }

    /// Returns the line for stderr, quoting names that could change the
    /// display. The JSON report keeps the original fields and description.
    pub fn diagnostic(&self) -> String {
        self.render(Format::Diagnostic)
    }

    /// Returns the diagnostic for a dry run, describing changes as pending.
    pub fn preview(&self) -> String {
        self.render(Format::Preview)
    }

    fn render(&self, format: Format) -> String {
        let diagnostic = format != Format::Description;
        let preview = format == Format::Preview;
        let show: fn(&str) -> Cow<'_, str> = if diagnostic {
            path::diagnostic
        } else {
            |text| Cow::Borrowed(text)
        };
        match self {
            Self::IndexCreate { path } => {
                if preview {
                    format!("Would create index: {}", show(path))
                } else {
                    format!("New index: {} (fill in its desc)", show(path))
                }
            }
            Self::PageAdopt { path, title } => {
                let seeded = title.as_deref().is_some_and(|title| !title.is_empty());
                if preview {
                    let title = if seeded { " (would seed title: from its H1)" } else { "" };
                    format!("Would adopt bare page: {}{title}", show(path))
                } else {
                    let title = if seeded { "; title: seeded from its H1" } else { "" };
                    format!("Adopted bare page: {} (frontmatter added{title})", show(path))
                }
            }
            Self::Restamp { path } => {
                let action = if preview { "Would restamp" } else { "Restamped" };
                format!("{action} {}: edited since its updated: stamp", show(path))
            }
            Self::LinkAdd { path, target, label } => {
                let action = if preview { "Would add" } else { "New" };
                format!("{action} link: [[{}|{}]] in {}", show(target), show(label), show(path))
            }
            Self::LinkPrune { path, target, label } => {
                let action = if preview { "Would prune" } else { "Pruned" };
                format!("{action} link: [[{}|{}]] from {}", show(target), show(label), show(path))
            }
            Self::DescOverwrite {
                path,
                target,
                label,
                page,
            } => {
                let action = if preview { "Would overwrite" } else { "Overwrote" };
                // A link target omits the page suffix.
                let page = match page.as_deref() {
                    Some(page) if !page.is_empty() => Cow::Borrowed(page),
                    _ => Cow::Owned(format!("{target}{PAGE_SUFFIX}")),
                };
                format!(
                    "{action} desc: [[{}|{}]] in {} (the page frontmatter desc wins; edit it in {})",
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

    /// Returns the ordered fields of a `lint --json` note.
    /// Replacing a field keeps its position. A resolver notice contributes
    /// `text` before the final description supplies its value.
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

    /// Returns the populated fields in JSON order.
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
