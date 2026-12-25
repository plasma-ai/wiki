//! The paths and errors the probe reports for a tree on disk.

use std::fs;
use std::os::unix;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;

use super::batch;
use crate::support::Sandbox;
use crate::support::TestResult;
use crate::support::tree::tree;

/// Checks that a scoped plan uses root-relative paths and null for unchanged files.
#[test]
fn a_plan_reports_proposed_text_without_writing_it() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::create_dir(root.join("notes"))?;
    fs::write(root.join("outside.md"), b"ok\n\xff")?;
    fs::write(
        root.join("notes/start.md"),
        "---\nname: notes/start\ndesc: Start.\ncreated: c\nupdated: u\n---\n",
    )?;
    fs::write(
        root.join("notes/_index.md"),
        "---\n\u{feff}\u{feff}\u{feff}\nname: n\n---\n",
    )?;
    let before = tree(&root)?;
    let plan =
        |scope: &str| json!({"name": "plan", "args": {"root": ".", "scope": scope, "instant": 0}});
    let [scoped, full] = batch(&sandbox, &[plan("notes"), plan("")])?;
    let stamp = "1970-01-01T00:00:00Z";
    let index = format!(
        "---\nname: notes\ndesc: ...\ncreated: {stamp}\nupdated: {stamp}\n---\n\n\
         # notes\n\n[[_index|..]]\n\n[[notes/start|start]]: Start.\n\n***\n"
    );
    let files = json!([["notes/start.md", null], ["notes/_index.md", index]]);
    let notices = [[
        "link_add",
        "New link: [[notes/start|start]] in notes/_index.md",
    ]];
    assert_eq!(scoped["returned"], json!([stamp, files, notices, []]));
    assert_eq!(
        full,
        json!({
            "raised": "PageDecodeError",
            "text": "outside.md: not valid UTF-8 at byte 3; re-save the file as UTF-8"
        })
    );
    assert_eq!(tree(&root)?, before);
    Ok(())
}

/// Checks that a walk and its counts describe the same scope and exclusions.
#[test]
fn a_walk_reports_relative_paths_and_exclusion_patterns() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(
        root.join(".wiki/settings.json"),
        r#"{"exclude":{"patterns":["draft.md"]}}"#,
    )?;
    fs::create_dir_all(root.join("docs/ref"))?;
    for path in ["docs/_index.md", "docs/page.md", "docs/ref/api.md"] {
        fs::write(root.join(path), "---\nname: page\n---\n")?;
    }
    fs::write(root.join("docs/draft.md"), "")?;
    fs::write(root.join("docs/bad.md"), b"\xff")?;
    let scope = json!({"root": ".", "scope": "docs"});
    let requests = [
        json!({"name": "walk", "args": scope}),
        json!({"name": "floor", "args": scope}),
        json!({"name": "skip_cause", "args": {"root": ".", "target": "docs/draft"}}),
    ];
    let [walk, floor, cause] = batch(&sandbox, &requests)?;
    let folders = json!([
        ["docs", true, ["docs/ref"], ["docs/bad.md", "docs/page.md"]],
        ["docs/ref", false, [], ["docs/ref/api.md"]]
    ]);
    let skipped = json!([
        ["docs/_index.md", "index", null],
        ["docs/draft.md", "pattern", "draft.md"]
    ]);
    assert_eq!(walk["returned"], json!([folders, skipped, [], []]));
    assert_eq!(floor["returned"], json!([2, 4, 3, 1, []]));
    assert_eq!(cause["returned"], json!(["pattern", "draft.md", []]));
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
    let request = json!({"name": "walk", "args": {"root": "wiki", "scope": ""}});
    let [reply] = batch(&sandbox, &[request])?;
    let walk = &reply["returned"];
    assert_eq!(walk[1], json!([[name, "gitignore", null]]));
    assert_eq!(walk[2], json!([name]));
    Ok(())
}

/// Checks that a bad request, a failed read and an unsupported tree have distinct replies.
#[test]
fn walk_failures_keep_their_error_kinds() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    fs::write(root.join("page.md"), "")?;
    unix::fs::symlink("loop", root.join("loop"))?;
    unix::fs::symlink("missing", root.join("_index.md"))?;
    let walk =
        |root: &str, scope: &str| json!({"name": "walk", "args": {"root": root, "scope": scope}});
    let requests = [
        walk("bad\0root", ""),
        walk(".", "page.md"),
        walk(".", "loop"),
        walk(".", ""),
    ];
    let [bad_root, file, cycle, broken] = batch(&sandbox, &requests)?;
    let error = bad_root["invalid"].as_str().expect("invalid root");
    assert!(error.contains("embedded null"), "{error}");
    assert_eq!(
        file,
        json!({
            "raised": "NotADirectoryError", "text": "[Errno 20] Not a directory: '[ROOT]/work/page.md'"
        })
    );
    assert_eq!(cycle["raised"], "OSError");
    assert_eq!(broken["refused"], "Cannot read _index.md (a broken link).");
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
    let [crlf, lf, invalid] = batch(&sandbox, &requests)?;
    assert_eq!(crlf["returned"], json!(["hi\n", true]));
    assert_eq!(lf["returned"], json!(["hi\n", false]));
    assert_eq!(invalid["raised"], "PageDecodeError");
    assert_eq!(
        invalid["text"],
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
    let results = batch(&sandbox, &requests);
    fs::set_permissions(locked, fs::Permissions::from_mode(0o755))?;
    for (result, path) in results?.iter().zip(["_index.md", "locked"]) {
        assert_eq!(result["raised"], "PermissionError", "{result}");
        assert!(result["text"].as_str().unwrap().contains(path), "{result}");
    }
    Ok(())
}

/// Checks that the same page has distinct file, link and rooted spellings.
#[test]
fn names_and_targets_use_their_own_path_forms() -> TestResult {
    let sandbox = Sandbox::wiki()?;
    let root = sandbox.work();
    fs::write(root.join("_index.md"), "---\nname: Handbook\n---\n")?;
    fs::create_dir(root.join("docs"))?;
    fs::write(root.join("docs/app.config.md"), "")?;
    let requests = [
        json!({"name": "resolve_path", "args": {"root": ".", "name": "docs/app.config"}}),
        json!({"name": "path_to_name", "args": {"root": ".", "path": "docs/app.config.md"}}),
        json!({"name": "target_page", "args": {"root": ".", "target": "docs/app.config"}}),
        json!({"name": "canonical_link_target", "args": {
            "root": ".", "path": "docs/app.config.md", "target": "."
        }}),
        json!({"name": "path_to_name", "args": {"root": ".", "path": ""}}),
    ];
    let [path, name, page, canonical, root_name] = batch(&sandbox, &requests)?;
    assert_eq!(path["returned"], json!(["docs/app.config.md", []]));
    assert_eq!(
        name["returned"],
        json!(["docs/app.config", "docs/app.config", true])
    );
    assert_eq!(page["returned"], "<root>/docs/app.config.md");
    assert_eq!(canonical["returned"], json!(["_index", "docs/_index", []]));
    assert_eq!(root_name["returned"], json!(["Handbook", null, null]));
    Ok(())
}

/// Checks that a nested folder keeps its resolved path alongside the refusal.
#[test]
fn a_refused_scope_is_distinct_from_a_failed_lookup() -> TestResult {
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
    let [nested, missing, outside, invalid] = batch(&sandbox, &requests)?;
    let refusal = "Path is inside the wiki at: [ROOT]/work/inner; nested wikis are not supported.";
    assert_eq!(nested["returned"], json!(["inner/area", refusal, []]));
    assert_eq!(missing["raised"], "FileNotFoundError");
    assert_eq!(outside["raised"], "ValueError");
    let error = invalid["invalid"].as_str().expect("invalid path");
    assert!(error.contains("a path below"), "{error}");
    Ok(())
}

/// Checks that a guest's index and settings errors name the folder relative to the host.
#[test]
fn guest_paths_and_failures_identify_the_link_folder() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work();
    for folder in ["host/.wiki", "guest/.wiki"] {
        fs::create_dir_all(root.join(folder))?;
    }
    fs::write(
        root.join("host/.wiki/settings.json"),
        r#"{"links":{"external":["../guest","../absent"]}}"#,
    )?;
    let settings = root.join("guest/.wiki/settings.json");
    fs::write(&settings, "{}")?;
    fs::write(root.join("guest/_index.md"), "")?;
    fs::write(root.join("guest/page.md"), "")?;
    let external = |target: &str| {
        json!({"name": "external_target", "args": {
            "root": "host", "target": target
        }})
    };
    let folders = json!({"name": "link_folders", "args": {"root": "host"}});
    let requests = [
        folders,
        external("../guest"),
        external("../guest/page"),
        external("../other/page"),
    ];
    let [folders, guest, page, other] = batch(&sandbox, &requests)?;
    let index = "../guest/_index";
    assert_eq!(folders["returned"], json!([null, ["../absent"]]));
    assert_eq!(
        guest["returned"],
        json!(["../guest", null, index, index, []])
    );
    assert_eq!(
        page["returned"],
        json!(["../guest", null, "../guest/page", null, []])
    );
    assert_eq!(other["returned"], json!([null, "../other", null, null, []]));

    fs::write(settings, r#"{"exclude":1}"#)?;
    fs::write(root.join("host/page.md"), "[[../guest]]")?;
    let lint = |content: Option<&str>| {
        json!({"name": "lint_stale_links", "args": {
            "root": "host", "path": "page.md", "content": content, "strict": false
        }})
    };
    let [target, disk, supplied] = batch(
        &sandbox,
        &[external("../guest"), lint(None), lint(Some(""))],
    )?;
    let error = "links.external wiki '../guest': \
        The exclude block must be a JSON object in .wiki/settings.json.";
    for reply in [target, disk] {
        assert_eq!(reply, json!({"raised": "ValueError", "text": error}));
    }
    assert_eq!(supplied["returned"], json!([[], []]));
    Ok(())
}
