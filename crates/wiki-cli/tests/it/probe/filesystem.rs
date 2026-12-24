//! Tests for the probe's walk, page, name and link answers.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;

use super::answers;
use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that a scoped walk reports relative paths, exclusion causes and the whole Git fence.
#[test]
fn a_scoped_walk_keeps_root_relative_paths_and_counts_scoped_files() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    sandbox.git(&root, &["init", "-q"])?;
    fs::write(root.join(".gitignore"), "*.log\n")?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude": {"patterns": ["draft.md"]}}"#,
    )?;
    fs::create_dir_all(root.join("docs/ref"))?;
    for path in ["docs/_index.md", "docs/page.md", "docs/ref/api.md"] {
        fs::write(root.join(path), "---\nname: page\n---\n")?;
    }
    fs::write(root.join("docs/ref/bad.md"), b"\xff")?;
    for path in ["docs/.hidden", "docs/draft.md", "docs/run.log", "other.log"] {
        fs::write(root.join(path), "")?;
    }
    unix::fs::symlink("page.md", root.join("docs/link.md"))?;

    let skip =
        |target: &str| json!({"name": "skip_cause", "args": {"root": ".", "target": target}});
    let requests = [
        json!({"name": "walk", "args": {"root": ".", "scope": "docs"}}),
        json!({"name": "floor", "args": {"root": ".", "scope": "docs"}}),
        skip("docs/draft"),
        skip("docs/link"),
        skip("docs/run.log"),
        skip("docs/page"),
    ];
    let results = answers(&sandbox, &requests)?;
    let walk = &results[0]["returned"];
    assert_eq!(
        walk[0],
        json!([
            ["docs", true, ["docs/ref"], ["docs/page.md"]],
            [
                "docs/ref",
                false,
                [],
                ["docs/ref/api.md", "docs/ref/bad.md"]
            ]
        ])
    );
    assert_eq!(
        walk[1],
        json!([
            ["docs/.hidden", "dot", null],
            ["docs/_index.md", "index", null],
            ["docs/draft.md", "pattern", "draft.md"],
            ["docs/link.md", "link", null],
            ["docs/run.log", "gitignore", null]
        ])
    );
    assert_eq!(walk[2], json!(["docs/run.log", "other.log"]));
    assert_eq!(walk[3], json!([]));
    assert_eq!(results[1]["returned"], json!([2, 4, 3, 1, []]));
    assert_eq!(results[2]["returned"], json!(["pattern", "draft.md", []]));
    assert_eq!(results[3]["returned"], json!(["link", null, []]));
    assert_eq!(results[4]["returned"], json!(["gitignore", null, []]));
    assert_eq!(results[5]["returned"], json!([null, null, []]));
    Ok(())
}

/// Checks that exclusions and the Git fence both preserve a path that is not UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_paths_are_byte_arrays() -> TestResult {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    sandbox.git(&work, &["init", "-q"])?;
    fs::write(work.join(".gitignore"), "*.log\n")?;
    fs::create_dir(work.join("wiki"))?;
    let name = b"\xff.log";
    fs::write(work.join("wiki").join(OsStr::from_bytes(name)), "")?;
    let results = answers(
        &sandbox,
        &[json!({"name": "walk", "args": {"root": "wiki", "scope": ""}})],
    )?;
    let walk = &results[0]["returned"];
    assert_eq!(walk[1], json!([[name, "gitignore", null]]));
    assert_eq!(walk[2], json!([name]));
    Ok(())
}

/// Checks that the probe distinguishes a bad request, Python exceptions and a refused index.
#[test]
fn walk_failures_keep_their_error_kinds() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    fs::write(root.join("page.md"), "")?;
    unix::fs::symlink("loop", root.join("loop"))?;
    unix::fs::symlink("missing", root.join("_index.md"))?;
    let bad_root = |name: &str| json!({"name": name, "args": {"root": "bad\0root", "scope": ""}});
    let requests = [
        bad_root("walk"),
        bad_root("floor"),
        json!({"name": "floor", "args": {"root": ".", "scope": "page.md"}}),
        json!({"name": "walk", "args": {"root": ".", "scope": "loop"}}),
        json!({"name": "walk", "args": {"root": ".", "scope": ""}}),
    ];
    let results = answers(&sandbox, &requests)?;
    for result in &results[..2] {
        assert!(
            result["invalid"]
                .as_str()
                .unwrap()
                .contains("embedded null")
        );
    }
    assert_eq!(results[2]["raised"], "NotADirectoryError");
    assert_eq!(
        results[2]["text"],
        "[Errno 20] Not a directory: '[ROOT]/work/page.md'"
    );
    assert_eq!(results[3]["raised"], "OSError");
    assert_eq!(
        results[4]["refused"],
        "Cannot read _index.md (a broken link)."
    );
    Ok(())
}

/// Checks that each request raises a value error naming the settings block it reads.
#[test]
fn malformed_settings_identify_the_block_each_probe_uses() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir(root.join("docs"))?;
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude": 1, "links": {"external": 7}}"#,
    )?;
    let requests = [
        json!({"name": "walk", "args": {"root": ".", "scope": ""}}),
        json!({"name": "floor", "args": {"root": ".", "scope": ""}}),
        json!({"name": "resolve_folder", "args": {"root": ".", "name": "docs"}}),
        json!({"name": "skip_cause", "args": {"root": ".", "target": "docs"}}),
        json!({"name": "canonical_link_target", "args": {
            "root": ".", "path": "_index.md", "target": "docs"
        }}),
        json!({"name": "link_folders", "args": {"root": "."}}),
        json!({"name": "external_target", "args": {"root": ".", "target": "../guest"}}),
    ];
    for (request, result) in requests.iter().zip(answers(&sandbox, &requests)?) {
        let block = match request["name"].as_str().unwrap() {
            "link_folders" | "external_target" => "links.external",
            _ => "exclude",
        };
        assert_eq!(result["raised"], "ValueError", "{request}: {result}");
        assert!(
            result["text"].as_str().unwrap().contains(block),
            "{request}: {result}"
        );
    }
    Ok(())
}

/// Checks that a page reports carriage returns and the first undecodable byte.
#[test]
fn page_reads_distinguish_identical_text_with_different_endings() -> TestResult {
    let sandbox = Sandbox::new()?;
    let requests = [
        json!({"name": "page_text", "args": {"data": b"hi\r\n"}}),
        json!({"name": "page_text", "args": {"data": b"hi\n"}}),
        json!({"name": "page_text", "args": {"data": b"\xc3\xa9\xff"}}),
    ];
    let results = answers(&sandbox, &requests)?;
    assert_eq!(results[0]["returned"], json!(["hi\n", true]));
    assert_eq!(results[1]["returned"], json!(["hi\n", false]));
    assert_eq!(results[2]["raised"], "PageDecodeError");
    assert_eq!(
        results[2]["text"],
        "page.md: not valid UTF-8 at byte 2; re-save the file as UTF-8"
    );
    Ok(())
}

/// Checks that a denied index read and a failed walk for suggestions both raise permission errors.
#[test]
fn permission_errors_survive_name_resolution() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let index = sandbox.work().join("_index.md");
    fs::set_permissions(&index, fs::Permissions::from_mode(0o000))?;
    if fs::File::open(&index).is_ok() {
        return Ok(());
    }
    let locked = sandbox.work().join("locked");
    fs::create_dir(&locked)?;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    let requests = [
        json!({"name": "path_to_name", "args": {"root": ".", "path": ""}}),
        json!({"name": "resolve_path", "args": {"root": ".", "name": "missing"}}),
    ];
    let results = answers(&sandbox, &requests);
    fs::set_permissions(locked, fs::Permissions::from_mode(0o755))?;
    for (result, path) in results?.iter().zip(["_index.md", "locked"]) {
        assert_eq!(result["raised"], "PermissionError", "{result}");
        assert!(result["text"].as_str().unwrap().contains(path), "{result}");
    }
    Ok(())
}

/// Checks that a page has a relative file name, a link stem and a rooted target.
#[test]
fn names_and_targets_use_their_own_path_forms() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join("_index.md"),
        "---\n\u{feff}\u{feff}a: b\n# c\nname: [x]\n---\n",
    )?;
    fs::create_dir(root.join("docs"))?;
    fs::write(root.join("docs/app.config.md"), "")?;
    let canonical = |target: &str| {
        json!({"name": "canonical_link_target", "args": {
            "root": ".", "path": "docs/app.config.md", "target": target
        }})
    };
    let requests = [
        json!({"name": "path_to_name", "args": {"root": ".", "path": ""}}),
        json!({"name": "resolve_path", "args": {"root": ".", "name": "docs/app.config"}}),
        json!({"name": "path_to_name", "args": {"root": ".", "path": "docs/app.config.md"}}),
        json!({"name": "target_page", "args": {"root": ".", "target": "docs/app.config"}}),
        json!({"name": "target_page", "args": {"root": ".", "target": "absent"}}),
        canonical("."),
        canonical("../_index"),
    ];
    let results = answers(&sandbox, &requests)?;
    assert_eq!(results[0]["returned"], json!(["[x]", null, null]));
    assert_eq!(results[1]["returned"], json!(["docs/app.config.md", []]));
    assert_eq!(
        results[2]["returned"],
        json!(["docs/app.config", "docs/app.config", true])
    );
    assert_eq!(results[3]["returned"], "<root>/docs/app.config.md");
    assert_eq!(results[4], json!({"returned": null}));
    assert_eq!(results[5]["returned"], json!(["_index", "docs/_index", []]));
    assert_eq!(results[6]["returned"], json!([null, "_index", []]));
    Ok(())
}

/// Checks that a nested wiki refusal accompanies a successful resolution.
#[test]
fn nested_scope_returns_its_refusal_alongside_the_path() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let inner = sandbox.work().join("inner");
    fs::create_dir_all(inner.join(".wiki"))?;
    fs::write(inner.join(".wiki/settings.json"), "{}")?;
    fs::create_dir(inner.join("area"))?;
    let requests = [
        json!({"name": "resolve_folder", "args": {"root": ".", "name": "inner/area"}}),
        json!({"name": "resolve_folder", "args": {"root": ".", "name": "missing"}}),
        json!({"name": "resolve_path", "args": {"root": ".", "name": "../outside"}}),
        json!({"name": "path_to_name", "args": {"root": ".", "path": "../outside"}}),
    ];
    let results = answers(&sandbox, &requests)?;
    assert_eq!(
        results[0]["returned"],
        json!([
            "inner/area",
            "Path is inside the wiki at: [ROOT]/work/inner; nested wikis are not supported.",
            []
        ])
    );
    assert_eq!(results[1]["raised"], "FileNotFoundError");
    assert_eq!(results[2]["raised"], "ValueError");
    assert!(
        results[3]["invalid"]
            .as_str()
            .unwrap()
            .contains("a path below")
    );
    Ok(())
}

/// Checks that a link reports its containing folder, suggested entry, spelling and index separately.
#[test]
fn external_targets_distinguish_pages_folders_and_undeclared_links() -> TestResult {
    let sandbox = Sandbox::new()?;
    let work = sandbox.work();
    for path in ["host/.wiki", "guest/.wiki"] {
        fs::create_dir_all(work.join(path))?;
    }
    fs::write(
        work.join("host/.wiki/settings.json"),
        r#"{"links": {"external": ["../guest", "../absent"]}}"#,
    )?;
    let settings = work.join("guest/.wiki/settings.json");
    fs::write(&settings, "{}")?;
    fs::write(work.join("guest/_index.md"), "")?;
    fs::write(work.join("guest/page.md"), "")?;
    let external = |target: &str| json!({"name": "external_target", "args": {"root": "host", "target": target}});
    let requests = [
        json!({"name": "link_folders", "args": {"root": "host"}}),
        external("../guest"),
        external("../guest/page"),
        external("../other/page"),
        external("../absent/page"),
        external("."),
    ];
    let results = answers(&sandbox, &requests)?;
    assert_eq!(results[0]["returned"], json!([null, ["../absent"]]));
    let index = "../guest/_index";
    assert_eq!(
        results[1]["returned"],
        json!(["../guest", null, index, index, []])
    );
    assert_eq!(
        results[2]["returned"],
        json!(["../guest", null, "../guest/page", null, []])
    );
    assert_eq!(
        results[3]["returned"],
        json!([null, "../other", null, null, []])
    );
    assert_eq!(
        results[4]["returned"],
        json!(["../absent", null, null, null, []])
    );
    assert_eq!(results[5]["returned"], json!([null, null, null, null, []]));

    fs::write(settings, r#"{"exclude": 1}"#)?;
    let results = answers(&sandbox, &[external("../guest")])?;
    assert_eq!(results[0]["raised"], "ValueError");
    assert!(
        results[0]["text"]
            .as_str()
            .unwrap()
            .contains("links.external wiki '../guest'")
    );
    Ok(())
}
