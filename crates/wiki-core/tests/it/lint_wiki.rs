//! Tests for findings across a wiki and changes while lint reads it.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::AtomicBool;

use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::link::Links;
use wiki_core::link::SharedFence;
use wiki_core::lint;
use wiki_core::lint::Checks;
use wiki_core::lint::Issue;
use wiki_core::lint::LinkCheck;
use wiki_core::lint::LintError;
use wiki_core::name::ResolveNameError;
use wiki_core::notice::Notice;
use wiki_core::plan;
use wiki_core::sweep::SweepError;
use wiki_core::walk::PatternSource;

use crate::lint::findings;
use crate::lint::header;
use crate::lint::index;
use crate::lint::wiki;
use crate::support;
use crate::support::TestResult;
use crate::support::Wiki;

/// Checks that code beside a directive leaves the conflict and the link visible.
#[test]
fn directives_must_stand_alone_in_the_source() -> TestResult {
    let root = index(
        "[[page|page]]: Page.\n\n",
        "`x` <!-- start: no-lint -->\n[[./page]]\n<!-- end: no-lint --> `y`",
    );
    let page = "`x` <!-- start: no-lint -->\n<<<<<<< ours\n<!-- end: no-lint --> `y`";
    let wiki = wiki("{}", &[("_index.md", &root), ("page.md", page)])?;
    let run = wiki.lint("");
    assert_eq!(
        findings(&run.result?),
        [
            ("relative_link", "_index.md"),
            ("conflict_markers", "page.md")
        ]
    );
    assert!(run.notices.is_empty());
    Ok(())
}

/// Checks that folder, index and file problems follow walk order.
#[test]
fn issues_name_the_affected_entries_in_walk_order() -> TestResult {
    let root = index("", "Overview.").replace("name: wiki", "name: .hidden");
    let wiki = wiki(
        r#"{"naming":{"deny":"!"}}"#,
        &[
            ("_index.md", &root),
            ("bad!.txt", "Data."),
            ("notes.md", &header("notes", "Notes.")),
            ("bad!folder/_index.md", "# Unfinished\n"),
            ("notes/.wiki/settings.json", "{}"),
            ("notes/open.md", "---\nname: open\n"),
            (
                "notes/torn.md",
                "# Torn\n\n~~~\n<<<<<<< ours\n~~~\n[[missing]]\n",
            ),
            ("notes/.hidden.md", "# Invisible\n"),
        ],
    )?;
    let run = wiki.lint("");
    let issues = run.result?;
    assert_eq!(
        findings(&issues),
        [
            ("shadowed_page", "notes.md"),
            ("requires_update", "_index.md"),
            ("invalid_wiki_name", "_index.md"),
            ("invalid_page_name", "bad!.txt"),
            ("invalid_folder_name", "bad!folder"),
            ("truncated_index", "bad!folder/_index.md"),
            ("nested_wiki_root", "notes"),
            ("missing_index", "notes"),
            ("malformed_frontmatter", "notes/open.md"),
            ("conflict_markers", "notes/torn.md"),
        ]
    );
    assert_eq!(issues[0].fields(), [("folder", "notes".into())]);
    assert!(issues[8].text().contains("no closing ---"));
    assert_eq!(
        run.notices,
        [Notice::ContentEmpty {
            path: "bad!folder/_index.md".to_owned()
        }]
    );
    fs::create_dir(wiki.root.join("notes/inner"))?;
    assert!(matches!(
        wiki.lint("notes/inner").result,
        Err(LintError::Nested(_))
    ));
    Ok(())
}

/// Checks that a formatter's thematic break is distinguished from a
/// missing delimiter followed by a break in authored prose.
#[test_case("[[asset|asset]]: File.\n\n---\n\nOverview.\n", true, false, &[]; "break after rows")]
#[test_case(
    "\\[\\[asset|asset\\]\\]: File\ncontinued.\n___\n\nOverview.\n",
    true, true, &[]; "escaped row and continuation"
)]
#[test_case("[[asset|asset]]: File.\n\nProse.\n\n---\n", false, false, &[]; "break in prose")]
#[test_case(
    "[[asset|asset]]: File.\n\n",
    false, false, &[Notice::ContentEmpty { path: "_index.md".to_owned() }]; "ends after the rows"
)]
fn an_index_without_a_delimiter_identifies_formatter_damage(
    body: &str,
    mangled: bool,
    escaped: bool,
    notices: &[Notice],
) -> TestResult {
    let text = format!("{}\n{body}", header("wiki", "Root."));
    let wiki = wiki("{}", &[("_index.md", &text), ("asset", "")])?;
    let run = wiki.lint("");
    let issues = run.result?;
    let mut expected = vec![
        ("requires_update", "_index.md"),
        ("missing_delimiter", "_index.md"),
    ];
    if escaped {
        expected.push(("escaped_wikilinks", "_index.md"));
    }
    assert_eq!(findings(&issues), expected);
    assert_eq!(issues[1].text().contains("thematic break"), mangled);
    assert_eq!(run.notices, notices);
    Ok(())
}

/// Checks that two changed rows far apart in a long index produce
/// separate, readable excerpts and leave the file untouched.
#[test]
fn lint_shows_context_around_each_stale_index_row() -> TestResult {
    let wiki = wiki("{}", &[])?;
    let mut rows = String::new();
    for number in 0..12 {
        let page = format!("note{number:02}");
        let file = wiki.root.join(format!("{page}.md"));
        fs::write(file, header(&page, "Current."))?;
        let description = if matches!(number, 0 | 11) {
            "Stale."
        } else {
            "Current."
        };
        writeln!(rows, "[[{page}|{page}]]: {description}\n")?;
    }
    let root = index(&rows, "Overview.");
    fs::write(wiki.root.join("_index.md"), &root)?;
    let issues = wiki.lint("").result?;
    assert_eq!(findings(&issues), [("requires_update", "_index.md")]);
    let diff = issues[0].text();
    for page in ["note00", "note11"] {
        assert!(
            diff.contains(&format!("-[[{page}|{page}]]: Stale.")),
            "{diff}"
        );
        assert!(
            diff.contains(&format!("+[[{page}|{page}]]: Current.")),
            "{diff}"
        );
    }
    assert!(!diff.contains("note06"), "{diff}");
    assert_eq!(fs::read_to_string(wiki.root.join("_index.md"))?, root);
    Ok(())
}

/// Checks that CRLF alone needs no diff but a missing final newline
/// in an index is a reportable change.
#[test]
fn lint_distinguishes_crlf_from_a_missing_final_newline() -> TestResult {
    let root = index("[[page|page]]: Text.\n\n", "Overview.");
    let page = header("page", "Text.");
    let wiki = wiki(
        "{}",
        &[
            ("_index.md", &root.replace('\n', "\r\n")),
            ("page.md", &page.replace('\n', "\r\n")),
        ],
    )?;
    let run = wiki.lint("");
    assert_eq!(run.result?, []);
    assert_eq!(
        run.notices,
        [
            Notice::CrlfNotice {
                path: "_index.md".to_owned()
            },
            Notice::CrlfNotice {
                path: "page.md".to_owned()
            },
        ]
    );
    fs::write(wiki.root.join("_index.md"), root.trim_end_matches('\n'))?;
    let issues = wiki.lint("").result?;
    assert_eq!(findings(&issues), [("requires_update", "_index.md")]);
    assert_eq!(
        issues[0].text(),
        "_index.md: Requires update (final newline differs)"
    );
    Ok(())
}

/// Checks that overlapping exclusions blame a symlink before policy,
/// while a regular ignored target gets the Git-specific diagnosis.
#[test]
fn skipped_rows_name_the_cause_and_global_notes_precede_file_notes() -> TestResult {
    let rows = "[[alias|alias]]: Alias.\n\n[[ignored|ignored]]: Hidden.\n\n";
    let wiki = wiki(
        r#"{"exclude":{"patterns":["alias.md"," padded"]},"links":{"external":["../missing"]}}"#,
        &[
            ("_index.md", &index(rows, "[[ignored]] and [[gone]].")),
            (".gitignore", "alias.md\nignored.md\n"),
            (".gitattributes", "_index.md merge=wiki\n"),
            ("ignored.md", "# Ignored\n"),
        ],
    )?;
    unix::fs::symlink("ignored.md", wiki.root.join("alias.md"))?;
    wiki.git(&["init", "-q"])?;
    let run = wiki.lint("");
    let issues = run.result?;
    assert_eq!(
        findings(&issues),
        [
            ("requires_update", "_index.md"),
            ("symlink_link_target", "_index.md"),
            ("gitignored_link_target", "_index.md"),
        ]
    );
    for (issue, name) in issues[1..].iter().zip(["alias", "ignored"]) {
        assert_eq!(
            issue.fields(),
            [("target", name.into()), ("label", name.into())]
        );
    }
    assert_eq!(
        run.notices.iter().map(Notice::kind).collect::<Vec<_>>(),
        [
            "settings_warning",
            "merge_driver_unconfigured",
            "page_merge_unmapped",
            "link_folder_missing",
            "link_stale",
        ]
    );
    assert!(
        matches!(run.notices.last(), Some(Notice::LinkStale { target, .. }) if target == "gone")
    );
    Ok(())
}

/// Checks that the merge mapping probe skips excluded trees before the first walk.
#[test]
fn an_excluded_ignore_file_cannot_block_the_merge_mapping_check() -> TestResult {
    let wiki = wiki(
        r#"{"exclude":{"patterns":["vendor/"]}}"#,
        &[
            ("_index.md", &index("", "Overview.")),
            (".gitattributes", "_index.md merge=wiki\n"),
            ("vendor/hidden.md", ""),
        ],
    )?;
    wiki.git(&["init", "-q"])?;
    support::fifo(&wiki.root.join("vendor/.gitignore"))?;
    let run = wiki.lint("");
    assert_eq!(run.result?, []);
    assert_eq!(
        run.notices,
        [Notice::MergeDriverUnconfigured, Notice::PageMergeUnmapped]
    );
    Ok(())
}

/// Checks that the plan and the checks of a pruned row share a single
/// warning when Git cannot draw the host's fence.
#[test]
fn the_unavailable_host_fence_is_noted_once() -> TestResult {
    let mut wiki = wiki(
        "{}",
        &[
            (
                "_index.md",
                &index("[[.hidden|.hidden]]: Hidden.\n\n", "Overview."),
            ),
            (".hidden.md", "# Hidden\n"),
        ],
    )?;
    wiki.git(&["init", "-q"])?;
    wiki.git = support::git_on(wiki.dir.path().as_os_str());
    let run = wiki.lint("");
    assert_eq!(
        findings(&run.result?),
        [
            ("requires_update", "_index.md"),
            ("broken_link", "_index.md")
        ]
    );
    assert_eq!(run.notices, [Notice::GitFenceUnavailable]);
    Ok(())
}

/// Checks that stopping before scope lookup or the first Git probe
/// yields an interrupt, distinct from a missing folder.
#[test]
fn a_stopped_lint_never_reports_an_invalid_scope() -> TestResult {
    let wiki = wiki("{}", &[("notes/a.md", "")])?;
    let stopped = AtomicBool::new(true);
    for scope in ["notes", ""] {
        let run = wiki.lint_with(scope, Context::new(&stopped));
        assert!(
            matches!(run.result, Err(LintError::Interrupted(_))),
            "{scope:?}"
        );
    }
    assert!(matches!(
        wiki.lint("missing").result,
        Err(LintError::Scope(ResolveNameError::FolderNotFound { name, .. })) if name == "missing"
    ));
    Ok(())
}

/// Checks that an external alias into the wiki is refused even without
/// a link and before a bad scope or unreadable page.
#[test]
fn an_inward_alias_is_refused_before_scope_resolution() -> TestResult {
    let wiki = wiki(r#"{"links":{"external":["../alias"]}}"#, &[])?;
    unix::fs::symlink(&wiki.root, wiki.root.join("../alias"))?;
    fs::write(wiki.root.join("bad.md"), b"\xff")?;
    let error = wiki.lint("absent").result.expect_err("alias refusal");
    assert_eq!(
        error.to_string(),
        "Invalid links.external folder '../alias': resolves inside the wiki root through an alias in .wiki/settings.json."
    );
    Ok(())
}

/// Checks that lint never falls back to defaults when policy is in
/// the legacy location or only in Git's index.
#[test]
fn a_displaced_settings_file_stops_lint_before_the_walk() -> TestResult {
    let wiki = wiki(r#"{"exclude":{"patterns":["private.md"]}}"#, &[])?;
    wiki.git(&["init", "-q"])?;
    wiki.git(&["add", ".wiki/settings.json"])?;
    fs::write(wiki.root.join("private.md"), b"\xff")?;
    let legacy = wiki.root.join("_config");
    fs::rename(wiki.root.join(".wiki"), &legacy)?;
    assert!(matches!(
        wiki.lint("").result,
        Err(LintError::Sweep(SweepError::MisplacedSettings))
    ));
    fs::rename(legacy, wiki.root.join("../saved"))?;
    assert!(matches!(
        wiki.lint("").result,
        Err(LintError::Sweep(SweepError::LostSettings))
    ));
    assert!(!wiki.root.join(".wiki").exists());
    Ok(())
}

/// Checks that an inaccessible subtree cannot silently pass lint.
#[test]
fn an_unreadable_folder_stops_the_walk() -> TestResult {
    let wiki = wiki("{}", &[("notes/page.md", "# Page\n")])?;
    let folder = wiki.root.join("notes");
    let mode = fs::metadata(&folder)?.permissions();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000))?;
    let run = wiki.lint("");
    fs::set_permissions(folder, mode)?;
    let Err(LintError::Walk(error)) = run.result else {
        anyhow::bail!("expected the walk to fail, got {:?}", run.result);
    };
    let message = error.to_string();
    let denied = io::Error::from_raw_os_error(libc::EACCES).to_string();
    assert!(
        message.contains(&denied) && message.contains("notes"),
        "{message}"
    );
    Ok(())
}

/// A read boundary at which another process can change the tree.
#[derive(Clone, Copy, PartialEq)]
enum After {
    Walk,
    Pages,
    Indexes,
}

/// Creates a fully indexed section with a page and an unaffected sibling.
pub(super) fn section(settings: &str) -> TestResult<Wiki> {
    wiki(
        settings,
        &[
            (
                "_index.md",
                &index("[[notes/_index|notes/]]: Notes.\n\n", "Overview."),
            ),
            (
                "notes/_index.md",
                &format!(
                    "{}\n[[_index|..]]\n\n[[notes/a|a]]: Page.\n\n[[notes/b|b]]: Other.\n\n***\n\nOverview.\n",
                    header("notes", "Notes.")
                ),
            ),
            ("notes/a.md", &header("notes/a", "Page.")),
            ("notes/b.md", &header("notes/b", "Other.")),
        ],
    )
}

/// Runs the public lint stages separately so a change lands on a
/// known side of a read.
fn during_lint(wiki: &Wiki, at: impl Fn(After) -> TestResult) -> TestResult<Vec<Issue>> {
    let root = &wiki.root;
    let now = "2026-01-02T03:04:05Z";
    let context = support::running();
    let settings = &wiki.settings;
    let patterns = PatternSource::Settings(settings);
    let mut listing = wiki.listing();
    let tree = listing.walk(&RelativePath::root(), context).result?;
    at(After::Walk)?;
    let tree = plan::judge(root, tree);
    let links = Links::new(root, settings.links()?, wiki.places(), &[], &wiki.git);
    let fence = SharedFence::of(&listing);
    let link_check = LinkCheck::new(&links, patterns, &fence, false);
    let checks = Checks::new(
        root,
        settings,
        false,
        settings.timestamp()?,
        now,
        &link_check,
        context,
    );
    let (pages, checked) = lint::check_pages(root, &tree, now, false, &checks, context)?;
    at(After::Pages)?;
    let drafts = plan::stage_index_blocks(root, &tree, now, false, context)?;
    at(After::Indexes)?;
    let (indexes, folders) =
        lint::check_folders(root, &tree, &pages, drafts, now, settings, &checks, context)?;
    plan::finish(&mut listing, now.to_owned(), pages, indexes, context).result?;
    Ok(lint::pass(
        &tree,
        checked,
        folders,
        &mut HashSet::new(),
        &mut Vec::new(),
    )?)
}

/// Checks that deletion before a read is visible immediately while
/// deletion after it affects only the next run.
#[test_case("notes/a.md", After::Walk, "notes/_index.md", "notes/a"; "page before read")]
#[test_case("notes/a.md", After::Pages, "notes/_index.md", "notes/a"; "page after read")]
#[test_case("notes", After::Walk, "_index.md", "notes/_index"; "folder before read")]
#[test_case("notes", After::Indexes, "_index.md", "notes/_index"; "folder after read")]
fn a_deleted_entry_breaks_its_row_on_the_first_read_that_misses_it(
    entry: &str,
    after: After,
    parent: &str,
    target: &str,
) -> TestResult {
    let wiki = section("{}")?;
    let issues = during_lint(&wiki, |stage| {
        if stage == after {
            fs::rename(wiki.root.join(entry), wiki.root.join("../moved"))?;
        }
        Ok(())
    })?;
    let broken = [("requires_update", parent), ("broken_link", parent)];
    if after == After::Walk {
        assert_eq!(findings(&issues), broken);
        assert!(issues[0].text().contains(&format!("-[[{target}|")));
    } else {
        assert!(issues.is_empty(), "{issues:?}");
    }
    let next = wiki.lint("").result?;
    assert_eq!(findings(&next), broken);
    assert_eq!(next[1].fields()[0], ("target", target.into()));
    Ok(())
}

/// Checks that a page replaced by a link or FIFO is never read and
/// the remaining sibling is still checked at the right path.
#[test_case("link", "symlink_link_target"; "outside link")]
#[test_case("dangling", "symlink_link_target"; "dangling link")]
#[test_case("fifo", "broken_link"; "pipe")]
#[test_case("directory", "broken_link"; "directory")]
fn a_replacement_is_not_read_as_a_page(replacement: &str, cause: &str) -> TestResult {
    let wiki = section("{}")?;
    let page = wiki.root.join("notes/a.md");
    let issues = during_lint(&wiki, |stage| {
        if stage == After::Walk {
            fs::remove_file(&page)?;
            match replacement {
                "link" => {
                    fs::write(wiki.root.join("../outside"), b"\xff")?;
                    unix::fs::symlink("../../outside", &page)?;
                }
                "dangling" => unix::fs::symlink("missing", &page)?,
                "fifo" => support::fifo(&page)?,
                _ => fs::create_dir(&page)?,
            }
            fs::write(wiki.root.join("notes/b.md"), "<<<<<<< ours\n")?;
        }
        Ok(())
    })?;
    assert_eq!(
        findings(&issues),
        [
            ("requires_update", "notes/_index.md"),
            (cause, "notes/_index.md"),
            ("conflict_markers", "notes/b.md"),
        ]
    );
    assert_eq!(
        issues[1].fields(),
        [("target", "notes/a".into()), ("label", "a".into())]
    );
    Ok(())
}

/// Checks that a missing index can be rebuilt while an unexpected link
/// or directory in its place stops the run.
#[test_case("gone", ""; "removed")]
#[test_case("link", "a symlink"; "symlink")]
#[test_case("directory", "not a regular file"; "directory")]
fn the_index_is_checked_when_it_is_opened(replacement: &str, reason: &str) -> TestResult {
    let wiki = section("{}")?;
    let path = wiki.root.join("notes/_index.md");
    let result = during_lint(&wiki, |stage| {
        if stage == After::Pages {
            fs::remove_file(&path)?;
            match replacement {
                "link" => unix::fs::symlink("../_index.md", &path)?,
                "directory" => fs::create_dir(&path)?,
                _ => {}
            }
        }
        Ok(())
    });
    if reason.is_empty() {
        assert_eq!(findings(&result?), [("missing_index", "notes")]);
    } else {
        let error = result.expect_err("unexpected index type");
        assert_eq!(
            error.to_string(),
            format!("Cannot read notes/_index.md ({reason}).")
        );
    }
    Ok(())
}
