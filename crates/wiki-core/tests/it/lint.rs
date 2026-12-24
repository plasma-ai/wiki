//! Tests for lint's field diagnostics and the boundaries of authored text.

use std::fs;
use std::os::unix;
use std::path::PathBuf;

use tempfile::TempDir;
use test_case::test_case;
use wiki_core::Context;
use wiki_core::RelativePath;
use wiki_core::Run;
use wiki_core::git::Git;
use wiki_core::lint;
use wiki_core::lint::CheckedFile;
use wiki_core::lint::FileKind;
use wiki_core::lint::Issue;
use wiki_core::lint::IssueKind;
use wiki_core::lint::LintError;
use wiki_core::notice::Notice;
use wiki_core::root::Places;
use wiki_core::settings::Settings;
use wiki_core::settings::TimestampPolicy;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;
use wiki_pytext::time::Format;
use wiki_pytext::time::TzInfo;

use crate::support;
use crate::support::TestResult;

/// Stamps on files whose generated fields are current.
pub(super) const STAMPS: &str = "created: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z";

/// A lint project with its own home and space for sibling checkouts.
pub(super) struct Wiki {
    _guard: TempDir,
    pub(super) root: PathBuf,
    pub(super) home: PathBuf,
    pub(super) git: Git,
}

impl Wiki {
    /// Creates a wiki with a literal settings file and the given contents.
    pub(super) fn new(settings: &str, files: &[(&str, &str)]) -> TestResult<Self> {
        let guard = tempfile::Builder::new().prefix("wiki-test-").tempdir()?;
        let top = guard.path().canonicalize()?;
        let root = top.join("wiki");
        let home = top.join("home");
        fs::create_dir(&home)?;
        support::files(&root, &[(".wiki/settings.json", settings)])?;
        support::files(&root, files)?;
        let git = Git::new(support::vars(&home, support::path()));
        Ok(Self {
            _guard: guard,
            root,
            home,
            git,
        })
    }

    /// Returns the locations used to distinguish user and wiki settings.
    pub(super) fn places(&self) -> Places<'_> {
        Places {
            cwd: Ok(&self.root),
            home: Some(&self.home),
        }
    }

    /// Lints the named folder, or the whole wiki for an empty name.
    pub(super) fn lint(&self, scope: &str) -> Run<Vec<Issue>, LintError> {
        self.lint_with(scope, support::running())
    }

    /// Lints a scope under the caller's interrupt flag.
    pub(super) fn lint_with(
        &self,
        scope: &str,
        context: Context<'_>,
    ) -> Run<Vec<Issue>, LintError> {
        let settings = Settings::new(self.root.clone(), Vec::new());
        let mut listing = Listing::new(
            self.root.clone(),
            PatternSource::Settings(&settings),
            &self.git,
        );
        lint::lint(
            &mut listing,
            &settings,
            scope,
            self.places(),
            &[],
            Some(1_767_323_045),
            context,
        )
    }

    /// Runs Git in the wiki.
    pub(super) fn git(&self, args: &[&str]) -> TestResult {
        let output = self
            .git
            .run(&self.root, args, None, support::running())?
            .expect("Git on PATH");
        anyhow::ensure!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    }
}

/// Returns the root index with the given rows and prose.
pub(super) fn index(rows: &str, prose: &str) -> String {
    format!("---\nname: wiki\ndesc: Root.\n{STAMPS}\n---\n\n# wiki\n\n{rows}***\n\n{prose}\n")
}

/// Returns the kind and path of every issue in report order.
pub(super) fn findings(issues: &[Issue]) -> Vec<(&'static str, &str)> {
    issues
        .iter()
        .map(|issue| (issue.kind().name(), issue.path()))
        .collect()
}

/// Checks the block as written, independently of changes to generated text.
fn block(fields: &str, titles_required: bool) -> TestResult<(Vec<Issue>, Vec<Notice>)> {
    let text = format!("---\n{fields}\n---\n");
    let (block, _) = wiki_format::parse_page(&text);
    let file = CheckedFile {
        kind: FileKind::Page,
        path: &RelativePath::new("math.md")?,
        text: &text,
        crlf: false,
        block: block.as_ref(),
        planned: &text,
        refusal: None,
    };
    let format = "%Y-%m-%dT%H:%M:%SZ";
    let timestamp = TimestampPolicy {
        format: Format::new(format)?,
        format_text: format.to_owned(),
        zone: TzInfo::UTC,
        zone_key: None,
    };
    let run = lint::lint_block(&file, titles_required, &timestamp);
    Ok((run.result?, run.notices))
}

/// Checks that invalid YAML identifies the offending line and explains
/// what a strict reader would lose.
#[test_case("- a\n- b", 1, "frontmatter is not a mapping", "key: value pairs"; "sequence")]
#[test_case("name: *missing", 2, "found undefined alias", "drops the whole block"; "undefined alias")]
#[test_case(r#"name: "\xg0""#, 2, "did not find expected hexadecimal number", "double each backslash"; "broken escape")]
#[test_case("name: math\n[x]: 1", 3, "a key is not a scalar", "line grammar"; "collection key")]
#[test_case("name: math\ndesc: A.\nname: physics", 4, "duplicate key 'name' (first at line 2)", "reads the first"; "duplicate")]
fn invalid_yaml_names_the_fault_and_its_consequence(
    fields: &str,
    line: usize,
    reason: &str,
    advice: &str,
) -> TestResult {
    let (issues, notes) = block(fields, false)?;
    assert_eq!(findings(&issues), [("invalid_yaml", "math.md")]);
    assert_eq!(
        issues[0].fields(),
        [("line", line.into()), ("reason", reason.into())]
    );
    assert!(issues[0].text().contains(advice), "{issues:?}");
    assert!(notes.is_empty());
    Ok(())
}

/// Checks that only authored text counts as a required title, and
/// collections are allowed in tags alone.
#[test_case("title: null", "missing_title"; "plain null")]
#[test_case("title: 'null'", ""; "quoted null")]
#[test_case("title: [a, b]", "nonscalar_field"; "collection")]
#[test_case(r#"title: "\frac + \theta\x01""#, "control_character"; "double quoted escapes")]
#[test_case(r"title: '\frac + \theta'", ""; "single quoted text")]
fn required_titles_keep_the_yaml_distinctions(title: &str, expected: &str) -> TestResult {
    let (issues, notes) = block(&format!("tags: [a, b]\n{title}"), true)?;
    assert!(notes.is_empty());
    if expected.is_empty() {
        assert!(issues.is_empty(), "{issues:?}");
        return Ok(());
    }
    assert_eq!(findings(&issues), [(expected, "math.md")]);
    match issues[0].kind() {
        IssueKind::ControlCharacter => {
            let characters = vec![
                "U+000C".to_owned(),
                "U+0009".to_owned(),
                "U+0001".to_owned(),
            ];
            assert_eq!(
                issues[0].fields(),
                [
                    ("field", "title".into()),
                    ("line", 3.into()),
                    ("characters", characters.into()),
                ]
            );
            assert!(
                issues[0]
                    .text()
                    .contains(r"U+000C (\f), U+0009 (\t), U+0001;")
            );
        }
        IssueKind::NonscalarField => assert_eq!(
            issues[0].fields(),
            [("field", "title".into()), ("line", 3.into())]
        ),
        _ => assert!(issues[0].fields().is_empty()),
    }
    Ok(())
}

/// Checks that collection stamps are reported as written, whether
/// the value starts on the key line or below it.
#[test]
fn invalid_stamps_keep_their_authored_values() -> TestResult {
    let (issues, notes) = block("created: [soon]\nupdated:\n  date: later", false)?;
    assert!(notes.is_empty());
    assert_eq!(findings(&issues), [("unparseable_stamp", "math.md"); 2]);
    for (issue, (field, value)) in issues
        .iter()
        .zip([("created", "[soon]"), ("updated", "date: later")])
    {
        assert_eq!(
            issue.fields(),
            [("field", field.into()), ("value", value.into())]
        );
    }
    Ok(())
}

/// Checks that keys without editable lines draw one refusal, even
/// when their values would otherwise trigger field errors.
#[test]
fn an_indented_mapping_reports_the_block_and_its_readable_description() -> TestResult {
    let text = "---\n  name: wiki\n  title: \"\\frac\"\n  desc: Text\n  category: [a]\n  created: [soon]\n\
                ---\n\n# wiki\n\n***\n\nOverview.\n";
    let wiki = Wiki::new("{}", &[("_index.md", text)])?;
    let issues = wiki.lint("").result?;
    assert_eq!(
        findings(&issues),
        [
            ("malformed_frontmatter", "_index.md"),
            ("missing_period", "_index.md"),
        ]
    );
    assert!(
        issues[0]
            .text()
            .contains("keys are not column-0 key: value lines")
    );
    assert_eq!(issues[1].text(), "_index.md: Missing period in desc");
    Ok(())
}

/// Checks that a description is measured in code points, including the period.
#[test]
fn the_long_description_note_starts_at_501_code_points() -> TestResult {
    let text = "😀".repeat(499);
    assert_eq!(block(&format!("desc: {text}."), false)?, (vec![], vec![]));
    let (issues, notes) = block(&format!("desc: {text}é."), false)?;
    assert!(issues.is_empty());
    assert_eq!(
        notes,
        [Notice::DescLong {
            path: "math.md".to_owned(),
            length: 501
        }]
    );
    Ok(())
}

/// Checks that the volume decides whether a page's stem reaches a folder,
/// even when an excluded sibling shares the page's inode.
#[test]
fn shadowed_pages_follow_the_volumes_case_rules() -> TestResult {
    let wiki = Wiki::new(
        r#"{"exclude":{"patterns":["notes.md"]}}"#,
        &[
            ("Guides/_index.md", ""),
            ("guides.md", ""),
            ("notes/_index.md", ""),
        ],
    )?;
    fs::hard_link(wiki.root.join("guides.md"), wiki.root.join("notes.md"))?;
    let issues = wiki.lint("").result?;
    let shadowed: Vec<_> = issues
        .iter()
        .filter(|issue| issue.kind() == IssueKind::ShadowedPage)
        .map(Issue::text)
        .collect();
    if wiki.root.join("guides").is_dir() {
        assert_eq!(shadowed, ["guides.md: Shadowed by folder Guides/"]);
    } else {
        assert!(shadowed.is_empty(), "{shadowed:?}");
    }
    Ok(())
}

/// Checks that a folder can only shadow a page admitted by the walk.
#[test]
fn unlisted_pages_are_not_shadowed() -> TestResult {
    let wiki = Wiki::new(
        r#"{"exclude":{"patterns":["notes.md"]}}"#,
        &[("notes.md", ""), ("notes/file", ""), ("other/file", "")],
    )?;
    unix::fs::symlink("notes.md", wiki.root.join("other.md"))?;
    let issues = wiki.lint("").result?;
    assert_eq!(
        findings(&issues),
        [
            ("missing_index", "."),
            ("missing_index", "notes"),
            ("missing_index", "other"),
        ]
    );
    Ok(())
}

/// Checks that the Kelvin sign can match K when the page has no exact
/// row, but cannot claim the same file as an exact row.
#[test]
fn normalized_targets_match_only_unclaimed_entries() -> TestResult {
    let rows = "[[\u{212a}|K]]: Other.\n\n[[K|K]]: First.\n\n[[S\u{212a}|SK]]: Second\n\n";
    let wiki = Wiki::new(
        "{}",
        &[
            ("_index.md", &index(rows, "Overview.")),
            ("K", ""),
            (
                "SK.md",
                &format!("---\nname: SK\ndesc: Second.\n{STAMPS}\n---\n\n# SK\n"),
            ),
        ],
    )?;
    let issues = wiki.lint("").result?;
    assert_eq!(
        findings(&issues),
        [
            ("requires_update", "_index.md"),
            ("broken_link", "_index.md")
        ]
    );
    assert_eq!(
        issues[1].fields(),
        [("target", "\u{212a}".into()), ("label", "K".into())]
    );
    Ok(())
}

/// Checks that the child owns a real description while a placeholder
/// leaves its row under the author's control.
#[test]
fn only_the_author_of_a_description_is_asked_for_a_period() -> TestResult {
    let rows = "[[a|a]]: First\n\n[[b|b]]: Second\n\n";
    let wiki = Wiki::new(
        "{}",
        &[
            ("_index.md", &index(rows, "Overview.")),
            (
                "a.md",
                "---\nname: a\ndesc: First # a comment.\ncreated: yesterday\nupdated: 2026-01-02T03:04:05Z\n---\n\n# a\n",
            ),
            (
                "b.md",
                &format!("---\nname: b\ndesc: ...\n{STAMPS}\n---\n\n# b\n"),
            ),
        ],
    )?;
    let run = wiki.lint("");
    let issues = run.result?;
    assert_eq!(
        findings(&issues),
        [
            ("missing_period", "_index.md"),
            ("missing_period", "a.md"),
            ("unparseable_stamp", "a.md"),
        ]
    );
    assert_eq!(
        issues[0].fields(),
        [("target", "b".into()), ("label", "b".into())]
    );
    assert!(issues[1].text().contains("YAML comment"));
    assert_eq!(
        issues[2].fields(),
        [("field", "created".into()), ("value", "yesterday".into())]
    );
    assert_eq!(
        run.notices,
        [Notice::DescMissing {
            path: "b.md".to_owned()
        }]
    );
    Ok(())
}

/// Checks that the first heading is generated but a later heading
/// and a formatter-damaged link belong to the author.
#[test]
fn a_page_reports_damage_only_in_authored_content() -> TestResult {
    let page = format!(
        "---\nname: page\ndesc: Text.\n{STAMPS}\n---\n\n# page\u{7}\n\nSee \\[\\[broken\\]\\].\n\n# Later\u{1}\n\nText\u{7}.\n"
    );
    let wiki = Wiki::new(
        "{}",
        &[
            ("_index.md", &index("[[page|page]]: Text.\n\n", "Overview.")),
            ("page.md", &page),
        ],
    )?;
    let run = wiki.lint("");
    assert_eq!(
        findings(&run.result?),
        [
            ("requires_update", "page.md"),
            ("escaped_wikilinks", "page.md")
        ]
    );
    assert_eq!(
        run.notices,
        [Notice::ContentControlCharacter {
            path: "page.md".to_owned(),
            line: 12,
            character: "U+0001".to_owned(),
            count: 2,
        }]
    );
    Ok(())
}

/// Checks that nesting invalidates the whole region. Code masks links
/// and wrap damage but its literal controls still count.
#[test]
fn a_nested_start_exposes_the_sample_and_reports_the_original_lines() -> TestResult {
    let sample =
        "<!-- start: no-lint -->\n[[gone]]\nhand-\nwritten\n- item\n\u{7}\n<!-- end: no-lint -->";
    let code = "~~~\n[[code]]\nword-\nwrap\u{c}\u{7}\n~~~\n<!-- [[comment]] -->";
    let text = index("", &format!("{sample}\n{code}"));
    let wiki = Wiki::new("{}", &[("_index.md", &text)])?;
    let clean = wiki.lint("");
    assert_eq!(clean.result?, []);
    assert_eq!(
        clean.notices,
        [Notice::ContentControlCharacter {
            path: "_index.md".to_owned(),
            line: 22,
            character: "U+000C".to_owned(),
            count: 2,
        }]
    );

    let nested = text.replace("[[gone]]", "[[gone]]\n<!-- start: no-lint -->");
    fs::write(wiki.root.join("_index.md"), nested)?;
    let run = wiki.lint("");
    let issues = run.result?;
    assert_eq!(
        findings(&issues),
        [
            ("region_marker", "_index.md"),
            ("hyphen_dangle", "_index.md"),
            ("wrapped_marker", "_index.md"),
        ]
    );
    assert!(
        issues[0]
            .text()
            .contains("Nested '<!-- start: no-lint -->' (line 14)")
    );
    assert_eq!(issues[1].fields(), [("line", 15.into())]);
    assert_eq!(issues[2].fields(), [("line", 17.into())]);
    assert_eq!(
        run.notices,
        [
            Notice::LinkStale {
                path: "_index.md".to_owned(),
                target: "gone".to_owned(),
                canonical: None
            },
            Notice::ContentControlCharacter {
                path: "_index.md".to_owned(),
                line: 18,
                character: "U+0007".to_owned(),
                count: 3
            },
        ]
    );
    Ok(())
}
