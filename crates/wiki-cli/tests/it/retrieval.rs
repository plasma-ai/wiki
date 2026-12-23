//! Integration tests for Tier A (relaxed/disjunctive search, rich evidence,
//! contextual match, batch physical-line reads) and Tier B (separate Schema v5
//! passage retrieval, Porter stemming, temporal & revision snapshots, bounded
//! 2-hop graph expansion, immutable snapshots, and derived-cache entity/topic
//! maps).

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Creates an initialized wiki with `.wiki/settings.json` and the given pages.
#[expect(
    clippy::disallowed_methods,
    reason = "integration test creates temporary fixture pages in sandbox"
)]
fn make_wiki(sandbox: &Sandbox, pages: &[(&str, &str)]) -> TestResult<PathBuf> {
    let root = sandbox.work().join("wiki");
    fs::create_dir_all(root.join(".wiki"))?;
    fs::write(root.join(".wiki/settings.json"), "{}\n")?;
    fs::write(
        root.join("_index.md"),
        "---\ntitle: Wiki\ndesc: Root index\n---\n\n# Wiki\n",
    )?;
    for (rel, body) in pages {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(full, body)?;
    }
    Ok(root)
}

/// Checks that `--relaxed` preserves strict hits identically, falls back to
/// stopword-filtered OR on zero strict hits while preserving `--tag` and scope,
/// and `--any` handles natural-language `OR` queries.
#[test]
fn relaxed_and_any_search_preserve_strict_hits_and_tags() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[
            (
                "ops/telemetry.md",
                "---\ntitle: Telemetry\ntags: [engineering]\n---\n\n\
                 # Telemetry\n\nUnusual telemetry threshold triggered during rollout.\n",
            ),
            (
                "ops/notes.md",
                "---\ntitle: Notes\ntags: [personal]\n---\n\n\
                 # Notes\n\nWeird personal note with no engineering tag.\n",
            ),
        ],
    )?;
    let path = root.display().to_string();

    // Strict query fails when a synonym isn't present.
    let strict = sandbox.run(&[
        "search",
        "weird OR strange OR unusual telemetry",
        "--path",
        &path,
        "--json",
    ])?;
    assert_eq!(strict.status.code(), Some(1), "{strict}");

    // `--relaxed` falls back to filtered OR and respects `--tag engineering`.
    let relaxed = sandbox.run(&[
        "search",
        "weird OR strange OR unusual telemetry",
        "--path",
        &path,
        "--relaxed",
        "--tag",
        "engineering",
        "--json",
    ])?;
    assert!(relaxed.status.success(), "{relaxed}");
    let doc: Value = serde_json::from_str(&relaxed.stdout)?;
    assert_eq!(doc["results"].as_array().map(Vec::len), Some(1));
    assert_eq!(doc["results"][0]["path"], "ops/telemetry.md");

    // When strict succeeds, `--relaxed` returns identical output to strict.
    let strict_ok = sandbox.run(&["search", "unusual telemetry", "--path", &path, "--json"])?;
    let relaxed_ok = sandbox.run(&[
        "search",
        "unusual telemetry",
        "--path",
        &path,
        "--relaxed",
        "--json",
    ])?;
    assert_eq!(strict_ok.stdout, relaxed_ok.stdout);

    // `--any` works immediately without requiring all terms.
    let any = sandbox.run(&[
        "search",
        "weird OR strange OR unusual telemetry",
        "--path",
        &path,
        "--any",
        "--json",
    ])?;
    assert!(any.status.success(), "{any}");
    let any_doc: Value = serde_json::from_str(&any.stdout)?;
    assert_eq!(any_doc["results"].as_array().map(Vec::len), Some(2));
    Ok(())
}

/// Checks rich evidence delivery: CRLF original-file byte spans, enclosing
/// headings + dates, metadata-only attribution (`match_field`), and guaranteed
/// valid JSON under tight `--max-bytes`.
#[test]
fn rich_evidence_reports_crlf_spans_metadata_matches_and_valid_json_budgets() -> TestResult {
    let sandbox = Sandbox::new()?;
    let crlf_page = "---\r\ntitle: Weekly Log\r\nevent_date: '2023-03-17'\r\n---\r\n\
                     ## [2023-03-17] (msg 184)\r\n\
                     I just bought a brand new offset smoker for brisket.\r\n\
                     It holds steady temperature for twelve hours.\r\n";
    let title_only = "---\ntitle: Aquamarine Catalog\ndesc: Rare gemstone list\n---\n\n\
                      Nothing about stones in the body prose.\n";
    let root = make_wiki(&sandbox, &[("log.md", crlf_page), ("gems.md", title_only)])?;
    let path = root.display().to_string();

    let out = sandbox.run(&[
        "search",
        "smoker brisket",
        "--path",
        &path,
        "--any",
        "--snippet-tokens",
        "48",
        "--passages",
        "2",
        "--with-heading",
        "--show-meta",
        "--json",
    ])?;
    assert!(out.status.success(), "{out}");
    let doc: Value = serde_json::from_str(&out.stdout)?;
    let hit = &doc["results"][0];
    assert_eq!(hit["path"], "log.md");
    assert_eq!(hit["meta"]["event_date"], "2023-03-17");
    let passage = &hit["passages"][0];
    assert_eq!(passage["heading"], "## [2023-03-17] (msg 184)");
    assert_eq!(passage["heading_line"], 5);
    assert_eq!(passage["event_date"], "2023-03-17");

    // Verify original-file CRLF byte offsets slice exact bytes on disk!
    let raw = fs::read(root.join("log.md"))?;
    let b_start = usize::try_from(passage["byte_start"].as_u64().expect("byte_start"))?;
    let b_end = usize::try_from(passage["byte_end"].as_u64().expect("byte_end"))?;
    let disk_slice = std::str::from_utf8(&raw[b_start..b_end])?;
    assert!(
        disk_slice.contains("offset smoker"),
        "disk_slice={disk_slice:?}"
    );

    // Metadata-only match reports `match_field` instead of fabricating a body passage.
    let meta_only = sandbox.run(&[
        "search",
        "Aquamarine",
        "--path",
        &path,
        "--passages",
        "1",
        "--show-meta",
        "--json",
    ])?;
    assert!(meta_only.status.success(), "{meta_only}");
    let meta_doc: Value = serde_json::from_str(&meta_only.stdout)?;
    assert_eq!(
        meta_doc["results"][0]["passages"][0]["match_field"],
        "title"
    );

    // Tight `--max-bytes` still emits syntactically valid JSON and marks `truncated: true`.
    let budgeted = sandbox.run(&[
        "search",
        "smoker Aquamarine",
        "--path",
        &path,
        "--any",
        "--passages",
        "2",
        "--show-meta",
        "--max-bytes",
        "550",
        "--json",
    ])?;
    assert!(budgeted.status.success(), "{budgeted}");
    assert!(
        budgeted.stderr.contains("Output truncated at 550 bytes."),
        "{budgeted}"
    );
    assert!(
        budgeted.stdout.len() <= 550,
        "output len {} exceeded 550",
        budgeted.stdout.len()
    );
    let budgeted_doc: Value = serde_json::from_str(&budgeted.stdout)?;
    assert_eq!(budgeted_doc["summary"]["truncated"], true);
    Ok(())
}

/// Checks contextual `wiki match`: `-C`/`-m` window merging, enclosing headings
/// with dates, `--sort recent`, `--after`/`--before`, `--normalize-flags`, and
/// `--max-bytes`.
#[test]
fn contextual_match_merges_windows_sorts_recent_and_normalizes_inline_flags() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[
            (
                "old.md",
                "---\ntitle: Old\nevent_date: '2022-01-10'\n---\n\
                 ## [2022-01-10] (msg 1)\n\
                 preamble\n\
                 vinyl record store visit\n\
                 trailing note\n",
            ),
            (
                "new.md",
                "---\ntitle: New\nevent_date: '2024-06-20'\n---\n\
                 ## [2024-06-20] (msg 2)\n\
                 line before\n\
                 bought a rare vinyl album\n\
                 second vinyl line\n\
                 third vinyl line\n\
                 line after\n",
            ),
        ],
    )?;
    let path = root.display().to_string();

    // `--sort recent` puts 2024-06-20 before 2022-01-10, `-m 2` caps matches at 2,
    // `-C 1` keeps context without duplicating overlapping lines, and `--normalize-flags`
    // accepts `\bEP\b|(?i)record store|vinyl` with `-i`.
    let out = sandbox.run(&[
        "match",
        "-i",
        "--normalize-flags",
        "-C",
        "1",
        "-m",
        "2",
        "--with-heading",
        "--show-meta",
        "--sort",
        "recent",
        r"\bEP\b|(?i)record store|vinyl",
        "--path",
        &path,
    ])?;
    assert!(out.status.success(), "{out}");
    let pos_new = out.stdout.find("new.md").expect("new.md present");
    let pos_old = out.stdout.find("old.md").expect("old.md present");
    assert!(pos_new < pos_old, "recent sort failed:\n{}", out.stdout);
    assert!(out.stdout.contains("## [2024-06-20] (msg 2)"));
    assert!(out.stdout.contains("line before"));
    // Match #3 ("third vinyl line") is only allowed as trailing `-` context, NOT `:` match!
    assert!(!out.stdout.contains(": third vinyl line"), "{}", out.stdout);
    assert!(out.stdout.contains("- third vinyl line"), "{}", out.stdout);

    // Temporal filter `--after 2024-01-01` excludes `old.md`.
    let filtered = sandbox.run(&[
        "match",
        "-i",
        "--lines",
        "--after",
        "2024-01-01",
        "vinyl",
        "--path",
        &path,
    ])?;
    assert!(filtered.status.success(), "{filtered}");
    assert!(filtered.stdout.contains("new.md"));
    assert!(!filtered.stdout.contains("old.md"));
    Ok(())
}

/// Checks batched `wiki read` and repeated two-value `--range PATH FIRST:LAST`
/// with 1-based physical lines preserving frontmatter and request order.
#[test]
fn batch_read_and_physical_line_ranges_preserve_order_and_fail_atomically() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[
            ("a.md", "---\ntitle: A\n---\nline4\nline5\nline6\n"),
            ("b.md", "b1\nb2\nb3\n"),
        ],
    )?;
    let path = root.display().to_string();

    let out = sandbox.run(&[
        "read", "--range", "a.md", "1:4", "--range", "a.md", "5:6", "--range", "b.md", "2:3",
        "--json", "--path", &path,
    ])?;
    assert!(out.status.success(), "{out}");
    let doc: Value = serde_json::from_str(&out.stdout)?;
    assert_eq!(doc["summary"]["results"], 3);
    assert_eq!(doc["results"][0]["path"], "a.md");
    assert_eq!(doc["results"][0]["line_start"], 1);
    assert_eq!(doc["results"][0]["line_end"], 4);
    assert_eq!(doc["results"][0]["text"], "---\ntitle: A\n---\nline4");
    assert_eq!(doc["results"][1]["text"], "line5\nline6");
    assert_eq!(doc["results"][2]["path"], "b.md");
    assert_eq!(doc["results"][2]["text"], "b2\nb3");

    // Atomic failure when any path in the batch is missing.
    let missing = sandbox.run(&["read", "a.md", "missing.md", "--json", "--path", &path])?;
    assert_eq!(missing.status.code(), Some(2), "{missing}");
    assert!(missing.stdout.is_empty());
    Ok(())
}

/// Checks Tier B end-to-end: separate `.wiki/cache/retrieval.v5.db` (never
/// creating/mutating `search.v2.db`), Porter `--stem`, temporal `--as-of` +
/// `--current-only` supersession (with competing successors visible), bounded
/// 2-hop graph discovery (`--hops 2 --entities`), immutable `--snapshot` mode,
/// and derived-cache `wiki map --entities` / `--topics`.
#[test]
fn retrieval_v5_supports_stemming_versions_two_hop_graph_snapshots_and_maps() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[
            (
                "policies/v1.md",
                "---\ntitle: Aggregator Policy v1\nevent_date: '2023-01-10'\nmemory_id: agg-pol-1\n---\n\n\
                 The legacy-aggregator service is owned by [[teams/platform|Platform Team]].\n\
                 Customers are purchasing annual plans.\n",
            ),
            (
                "policies/v2.md",
                "---\ntitle: Aggregator Policy v2\nevent_date: '2024-02-01'\nmemory_id: agg-pol-2\nsupersedes: agg-pol-1\n---\n\n\
                 The legacy-aggregator is retired; use [[services/nova|Nova Pipeline]] instead.\n",
            ),
            (
                "teams/platform.md",
                "---\ntitle: Platform Team\nevent_date: '2023-05-01'\n---\n\n\
                 Platform Team maintains [[services/escalation|Escalation Roster]] for incident routing.\n",
            ),
            (
                "services/escalation.md",
                "---\ntitle: Escalation Roster\nevent_date: '2024-01-15'\n---\n\n\
                 Primary escalation pager is @oncall-sre (alice@example.com) under ticket INC-902.\n",
            ),
            (
                "services/nova.md",
                "---\ntitle: Nova Pipeline\nevent_date: '2024-02-05'\n---\n\n\
                 Nova Pipeline replaces deprecated ingestion pipelines.\n",
            ),
        ],
    )?;
    let path = root.display().to_string();

    // 1. Rebuild retrieval v5 + publish immutable snapshot (does NOT create search.v2.db!).
    let snap_run = sandbox.run(&[
        "update",
        "--rebuild-retrieval",
        "--snapshot",
        "--path",
        &path,
    ])?;
    assert!(snap_run.status.success(), "{snap_run}");
    let snapshot_id = snap_run.stdout.trim_end_matches(['\r', '\n']).to_owned();
    assert!(
        snapshot_id.len() >= 16,
        "unexpected snapshot id: {snapshot_id:?}"
    );
    assert!(root.join(".wiki/cache/retrieval.v5.db").is_file());
    assert!(!root.join(".wiki/cache/search.v2.db").exists());

    // 2. Porter stemming matches `purchased` against `purchasing` in v1.md.
    let stem = sandbox.run(&[
        "search",
        "purchased",
        "--unit",
        "passage",
        "--stem",
        "--snapshot",
        &snapshot_id,
        "--json",
        "--path",
        &path,
    ])?;
    assert!(stem.status.success(), "{stem}");
    let stem_doc: Value = serde_json::from_str(&stem.stdout)?;
    assert_eq!(stem_doc["results"][0]["path"], "policies/v1.md");

    // 3. `--current-only` excludes superseded `v1.md`, while `--as-of 2023-06-01 --current-only`
    //    restores `v1.md` because `v2.md` was not yet effective in 2023!
    let current = sandbox.run(&[
        "search",
        "legacy-aggregator",
        "--unit",
        "passage",
        "--current-only",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(current.status.success(), "{current}");
    let current_doc: Value = serde_json::from_str(&current.stdout)?;
    let current_paths: Vec<&str> = current_doc["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(current_paths.contains(&"policies/v2.md"));
    assert!(!current_paths.contains(&"policies/v1.md"));

    let historical = sandbox.run(&[
        "search",
        "legacy-aggregator",
        "--unit",
        "passage",
        "--as-of",
        "2023-06-01",
        "--current-only",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(historical.status.success(), "{historical}");
    let hist_doc: Value = serde_json::from_str(&historical.stdout)?;
    let hist_paths: Vec<&str> = hist_doc["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(hist_paths.contains(&"policies/v1.md"));
    assert!(!hist_paths.contains(&"policies/v2.md"));

    // 4. Bounded 2-hop graph discovery: querying `legacy-aggregator` reaches
    //    `policies/v1.md` -> `teams/platform.md` (hop 1) -> `services/escalation.md` (hop 2)!
    let graph = sandbox.run(&[
        "search",
        "legacy-aggregator",
        "--unit",
        "passage",
        "--hops",
        "2",
        "--entities",
        "--limit",
        "10",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(graph.status.success(), "{graph}");
    let graph_doc: Value = serde_json::from_str(&graph.stdout)?;
    let graph_paths: Vec<&str> = graph_doc["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(
        graph_paths.contains(&"services/escalation.md"),
        "2-hop graph should discover escalation.md; got {graph_paths:?}"
    );

    // 5. Derived-cache `wiki map --entities`, `--entity`, and `--topics` (zero new markdown files).
    let entities = sandbox.run(&["map", "--entities", "--json", "--path", &path])?;
    assert!(entities.status.success(), "{entities}");
    let ent_doc: Value = serde_json::from_str(&entities.stdout)?;
    assert!(
        ent_doc["entities"]
            .as_array()
            .expect("entities")
            .iter()
            .any(|e| e["normalized"] == "legacy-aggregator")
    );

    let one_entity = sandbox.run(&[
        "map",
        "--entity",
        "legacy-aggregator",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(one_entity.status.success(), "{one_entity}");
    let one_doc: Value = serde_json::from_str(&one_entity.stdout)?;
    assert_eq!(one_doc["entities"][0]["mentions_count"], 2);

    let topics = sandbox.run(&[
        "map", "--topics", "--limit", "10", "--json", "--path", &path,
    ])?;
    assert!(topics.status.success(), "{topics}");
    let top_doc: Value = serde_json::from_str(&topics.stdout)?;
    assert!(!top_doc["topics"].as_array().expect("topics").is_empty());
    Ok(())
}

/// Checks competing `supersedes` successors stay visible as conflicts,
/// `--neighbors 1` merges adjacent chunks, missing `--snapshot` fails cleanly,
/// and mutually exclusive flag pairs exit 2.
#[test]
fn competing_revisions_neighbors_and_flag_validation_work() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[
            (
                "r0.md",
                "---\ntitle: Budget v0\nevent_date: '2024-01-01'\nmemory_id: budget-0\n---\n\n\
                 Original quarterly budget is 100k.\n",
            ),
            (
                "r1a.md",
                "---\ntitle: Budget v1A\nevent_date: '2024-03-01'\nupdated: '2024-03-05'\nmemory_id: budget-1a\nsupersedes: budget-0\n---\n\n\
                 Revised quarterly budget is 125k (Finance proposal).\n",
            ),
            (
                "r1b.md",
                "---\ntitle: Budget v1B\nevent_date: '2024-03-02'\nupdated: '2024-03-06'\nmemory_id: budget-1b\nsupersedes: budget-0\n---\n\n\
                 Revised quarterly budget is 140k (Engineering proposal).\n",
            ),
            (
                "multi.md",
                "---\ntitle: Multi\nevent_date: '2024-04-01'\n---\n\n\
                 ## Part One\nAlpha context paragraph before target.\n\n\
                 ## Part Two\nZirconium beacon appears exclusively in part two.\n\n\
                 ## Part Three\nOmega follow-up paragraph right after target.\n",
            ),
        ],
    )?;
    let path = root.display().to_string();

    // Competing successors both survive `--current-only` while `r0.md` is hidden.
    let conflict = sandbox.run(&[
        "search",
        "quarterly budget",
        "--unit",
        "passage",
        "--current-only",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(conflict.status.success(), "{conflict}");
    let doc: Value = serde_json::from_str(&conflict.stdout)?;
    let paths: Vec<&str> = doc["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(paths.contains(&"r1a.md"));
    assert!(paths.contains(&"r1b.md"));
    assert!(!paths.contains(&"r0.md"));

    // `--changed-since 2024-03-06` retains only `r1b.md`.
    let changed = sandbox.run(&[
        "search",
        "quarterly budget",
        "--unit",
        "passage",
        "--changed-since",
        "2024-03-06",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(changed.status.success(), "{changed}");
    let ch_doc: Value = serde_json::from_str(&changed.stdout)?;
    assert_eq!(ch_doc["results"].as_array().map(Vec::len), Some(1));
    assert_eq!(ch_doc["results"][0]["path"], "r1b.md");

    // `--neighbors 1` expands Part Two to include Part One and Part Three.
    let neigh = sandbox.run(&[
        "search",
        "Zirconium",
        "--unit",
        "passage",
        "--neighbors",
        "1",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(neigh.status.success(), "{neigh}");
    let neigh_doc: Value = serde_json::from_str(&neigh.stdout)?;
    let text_blob = neigh_doc["results"][0]["passages"][0]["text"]
        .as_str()
        .expect("passage text");
    assert!(text_blob.contains("Alpha context"), "{text_blob}");
    assert!(text_blob.contains("Zirconium beacon"), "{text_blob}");
    assert!(text_blob.contains("Omega follow-up"), "{text_blob}");

    // Missing snapshot fails cleanly with exit 2.
    let bad_snap = sandbox.run(&[
        "search",
        "Zirconium",
        "--snapshot",
        "deadbeef12345678",
        "--path",
        &path,
    ])?;
    assert_eq!(bad_snap.status.code(), Some(2), "{bad_snap}");

    // Mutually exclusive flag pairs exit 2 cleanly.
    for argv in [
        &["search", "foo", "--raw", "--relaxed", "--path", &path][..],
        &["search", "foo", "--raw", "--any", "--path", &path][..],
        &["search", "foo", "--relaxed", "--any", "--path", &path][..],
        &["match", "foo", "--lineno", "-C", "2", "--path", &path][..],
        &["match", "foo", "--lineno", "-A", "1", "--path", &path][..],
        &["match", "foo", "--lineno", "-B", "1", "--path", &path][..],
        &["update", "--check", "--rebuild-retrieval", "--path", &path][..],
        &["update", "--check", "--snapshot", "--path", &path][..],
        &["map", "--topics", "--entities", "--path", &path][..],
        &["map", "--topics", "--entity", "foo", "--path", &path][..],
    ] {
        let out = sandbox.run(argv)?;
        assert_eq!(out.status.code(), Some(2), "{argv:?}: {out}");
    }
    Ok(())
}

/// Covers text-mode rendering, option bound errors, scoped retrieval, sentinel
/// collision fallback, incremental v5 updates/backfill/corruption recovery, and
/// contextual match/read/map edge branches.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "integration test creates and mutates temporary fixture pages"
)]
fn text_modes_validation_bounds_and_incremental_v5_lifecycle_work() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[
            (
                "sub/a.md",
                "---\ntitle: Alpha\nevent_date: '2024-03-17'\ncreated: '2024-03-17'\nupdated: '2024-03-18'\ntags: [cobalt]\n---\n\n\
                 ## [2024-03-17] First\nAlpha telemetry signal with \u{E000}\u{00AB}sentinel\u{00BB}\u{E001} marker.\n\
                 Follow-up line.\n\n\
                 ## [2024-03-18] Second\nUnrelated paragraph.\n\
                 Another telemetry hit here.\n",
            ),
            (
                "sub/b.md",
                "---\ntitle: Beta\nevent_date: '2024-01-10'\ndesc: Rare sapphire summary\n---\n\n\
                 ## [2024-01-10] Early\nPlain body with purchasing notes and [[a|Alpha]].\n",
            ),
            (
                "other.md",
                "---\ntitle: Other\n---\n\nOut of scope telemetry.\n",
            ),
        ],
    )?;
    let path = root.display().to_string();

    // 1. Classic search with --min-score, --after, --before, --prefix --any, stopwords-only.
    let classic_filt = sandbox.run(&[
        "search",
        "telemetry",
        "sub",
        "--any",
        "--min-score",
        "0.2",
        "--after",
        "2024-03-01",
        "--before",
        "2024-04-01",
        "--path",
        &path,
    ])?;
    assert!(classic_filt.status.success(), "{classic_filt}");
    assert!(classic_filt.stdout.contains("sub/a.md"));
    assert!(!classic_filt.stdout.contains("other.md"));

    let prefix_any = sandbox.run(&[
        "search",
        "the and tele",
        "--any",
        "--prefix",
        "--path",
        &path,
    ])?;
    assert!(prefix_any.status.success(), "{prefix_any}");

    let stop_only = sandbox.run(&["search", "the and of", "--any", "--path", &path])?;
    assert!(stop_only.status.code().is_some_and(|c| c == 0 || c == 1));

    // 2. Evidence text mode, --section, sentinel collision fallback, metadata-only desc, zero hits.
    let ev_text = sandbox.run(&[
        "search",
        "telemetry",
        "sub",
        "--any",
        "--section",
        "--with-heading",
        "--show-meta",
        "--min-score",
        "0.1",
        "--after",
        "2024-03-01",
        "--max-bytes",
        "2000",
        "--path",
        &path,
    ])?;
    assert!(ev_text.status.success(), "{ev_text}");
    assert!(ev_text.stdout.contains("sub/a.md"));
    assert!(ev_text.stdout.contains("[2024-03-17]"));

    let desc_hit = sandbox.run(&[
        "search",
        "sapphire",
        "--passages",
        "1",
        "--show-meta",
        "--path",
        &path,
    ])?;
    assert!(desc_hit.status.success(), "{desc_hit}");
    assert!(desc_hit.stdout.contains("(desc)"));

    let ev_miss = sandbox.run(&[
        "search",
        "zzzznonexistentterm",
        "--passages",
        "1",
        "--with-heading",
        "--path",
        &path,
    ])?;
    assert_eq!(ev_miss.status.code(), Some(1));

    // 3. Contextual match: plain -C text, paths-only --after, --lineno --after, --field -m, --max-bytes truncation.
    let m_plain = sandbox.run(&["match", "-i", "-C", "1", "telemetry", "--path", &path])?;
    assert!(m_plain.status.success(), "{m_plain}");
    assert!(m_plain.stdout.contains("--\n"));

    let m_paths = sandbox.run(&[
        "match",
        "-i",
        "--after",
        "2024-03-01",
        "telemetry",
        "--path",
        &path,
    ])?;
    assert!(m_paths.status.success(), "{m_paths}");
    assert!(m_paths.stdout.contains("sub/a.md"));

    let m_lineno = sandbox.run(&[
        "match",
        "-i",
        "--lineno",
        "--after",
        "2024-03-01",
        "telemetry",
        "--path",
        &path,
    ])?;
    assert!(m_lineno.status.success(), "{m_lineno}");
    assert!(m_lineno.stdout.contains("sub/a.md:"));

    let m_field = sandbox.run(&[
        "match",
        "-i",
        "-f",
        "desc",
        "-m",
        "1",
        "--show-meta",
        "sapphire",
        "--path",
        &path,
    ])?;
    assert!(m_field.status.success(), "{m_field}");
    assert!(m_field.stdout.contains("sapphire"));

    let m_trunc = sandbox.run(&[
        "match",
        "-i",
        "-C",
        "1",
        "--max-bytes",
        "40",
        "telemetry",
        "--path",
        &path,
    ])?;
    assert!(m_trunc.status.success(), "{m_trunc}");
    assert!(m_trunc.stderr.contains("Output truncated at 40 bytes."));

    let m_miss = sandbox.run(&["match", "-i", "-C", "1", "zzzznonexistent", "--path", &path])?;
    assert_eq!(m_miss.status.code(), Some(1));

    // 4. Plain-text batch read + --range + read validation errors.
    let r_text = sandbox.run(&[
        "read", "sub/a.md", "--range", "sub/b.md", "1:3", "--path", &path,
    ])?;
    assert!(r_text.status.success(), "{r_text}");
    assert!(r_text.stdout.contains("==> sub/a.md <=="));
    assert!(r_text.stdout.contains("==> sub/b.md:1-3 <=="));

    // 5. Derived-cache map text modes (scoped + empty) and retrieval v5 incremental lifecycle:
    //    first build without Porter, then backfill Porter on `--stem`, modify + delete a page,
    //    corrupt retrieval.v5.db to verify self-healing, and query snapshot with scope.
    let map_ent_txt = sandbox.run(&[
        "map",
        "sub",
        "--entities",
        "--after",
        "2024-01-01",
        "--path",
        &path,
    ])?;
    assert!(map_ent_txt.status.success(), "{map_ent_txt}");

    let map_top_txt = sandbox.run(&[
        "map",
        "sub",
        "--topics",
        "--after",
        "2024-01-01",
        "--path",
        &path,
    ])?;
    assert!(map_top_txt.status.success(), "{map_top_txt}");

    let map_empty = sandbox.run(&[
        "map",
        "--entities",
        "--after",
        "2099-01-01",
        "--path",
        &path,
    ])?;
    assert!(map_empty.status.success());
    assert!(map_empty.stdout.contains("No entities found."));

    let map_top_empty =
        sandbox.run(&["map", "--topics", "--after", "2099-01-01", "--path", &path])?;
    assert!(map_top_empty.status.success());
    assert!(map_top_empty.stdout.contains("No topics found."));

    // Backfill Porter on existing v5 DB + --relaxed + --after/--before + --min-score.
    let v5_backfill = sandbox.run(&[
        "search",
        "purchased nonmatchingword",
        "sub",
        "--unit",
        "passage",
        "--relaxed",
        "--stem",
        "--after",
        "2024-01-01",
        "--before",
        "2025-01-01",
        "--min-score",
        "0.1",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(v5_backfill.status.success(), "{v5_backfill}");

    // Modify one page, delete another, add invalid UTF-8 file, then rebuild + snapshot twice (reuse path).
    fs::write(
        root.join("sub/a.md"),
        "---\ntitle: Alpha Updated\nevent_date: '2024-03-19'\n---\n\nUpdated telemetry content.\n",
    )?;
    fs::remove_file(root.join("other.md"))?;
    fs::write(root.join("sub/bad.md"), [0xff_u8, 0xfe_u8])?;
    let snap1 = sandbox.run(&[
        "update",
        "--rebuild-retrieval",
        "--snapshot",
        "--path",
        &path,
    ])?;
    assert!(snap1.status.success(), "{snap1}");
    let snap_id = snap1.stdout.trim_end_matches(['\r', '\n']).to_owned();
    let snap2 = sandbox.run(&["update", "--snapshot", "--path", &path])?;
    assert_eq!(snap2.stdout.trim_end_matches(['\r', '\n']), snap_id);

    // Query snapshot with scope and corrupt live retrieval.v5.db to verify self-healing.
    let snap_scoped = sandbox.run(&[
        "search",
        "telemetry",
        "sub",
        "--snapshot",
        &snap_id,
        "--json",
        "--path",
        &path,
    ])?;
    assert!(snap_scoped.status.success(), "{snap_scoped}");
    fs::write(root.join(".wiki/cache/retrieval.v5.db"), b"corrupt-bytes")?;
    let healed = sandbox.run(&[
        "search",
        "telemetry",
        "--unit",
        "passage",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(healed.status.success(), "{healed}");

    // 6. All invalid CLI option bounds exit 2 cleanly.
    for argv in [
        &["search", "x", "--snippet-tokens", "0", "--path", &path][..],
        &["search", "x", "--snippet-tokens", "65", "--path", &path][..],
        &["search", "x", "--min-score", "-0.1", "--path", &path][..],
        &["search", "x", "--min-score", "1.5", "--path", &path][..],
        &["search", "x", "--neighbors", "-1", "--path", &path][..],
        &["search", "x", "--hops", "-1", "--path", &path][..],
        &["search", "x", "--hops", "3", "--path", &path][..],
        &["search", "x", "--after", "bad-date", "--path", &path][..],
        &["search", "x", "--snapshot", "../bad", "--path", &path][..],
        &[
            "search",
            "x",
            "../bad",
            "--snapshot",
            &snap_id,
            "--path",
            &path,
        ][..],
        &["match", "x", "-C", "-1", "--path", &path][..],
        &["match", "x", "-m", "0", "--path", &path][..],
        &["match", "x", "--max-bytes", "0", "--path", &path][..],
        &["read", "sub/a.md", "-l", "0:1", "--json", "--path", &path][..],
        &[
            "read", "sub/a.md", "-w", "0:1", "--range", "sub/a.md", "1:2", "--path", &path,
        ][..],
        &["read", "sub/a.md", "sub/b.md", "-c", "0:1", "--path", &path][..],
        &["read", "--range", "sub/a.md", "bad", "--path", &path][..],
        &["read", "--range", "sub/a.md", "0:2", "--path", &path][..],
        &["read", "--range", "sub/a.md", "5:2", "--path", &path][..],
        &["read", "--range", "sub/a.md", "1:abc", "--path", &path][..],
        &["map", "--entities", "--limit", "0", "--path", &path][..],
    ] {
        let out = sandbox.run(argv)?;
        assert_eq!(out.status.code(), Some(2), "{argv:?}: {out}");
    }

    // 7. Additional CLI edge cases: created/updated meta JSON + text heading, passage zero-hit +
    // invalid raw FTS5 + Porter relaxed fallback + hops=1 entities, match truncation + blank
    // context line + warning notices, plain-text `map --entity`, and read warning notice.
    fs::write(
        root.join("sub/dated_full.md"),
        "---\ntitle: Full Meta\nevent_date: '2024-04-02'\ncreated: '2024-04-01'\nupdated: '2024-04-03'\n---\n\n\
         ## Summary\n\nDetailed purchasing telemetry record.\n\nAnother telemetry line for match budget.\n",
    )?;
    let full_json = sandbox.run(&[
        "search",
        "purchasing",
        "--show-meta",
        "--with-heading",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(full_json.status.success(), "{full_json}");
    let fj: Value = serde_json::from_str(&full_json.stdout)?;
    assert!(fj["results"][0]["meta"]["created_at"].is_i64());
    assert!(fj["results"][0]["meta"]["updated_at"].is_i64());

    let full_txt = sandbox.run(&[
        "search",
        "purchasing",
        "--show-meta",
        "--with-heading",
        "--passages",
        "1",
        "--path",
        &path,
    ])?;
    assert!(full_txt.status.success(), "{full_txt}");
    assert!(full_txt.stdout.contains("## Summary"));

    let p_zero = sandbox.run(&[
        "search",
        "zzzznonexistentterm",
        "--unit",
        "passage",
        "--json",
        "--path",
        &path,
    ])?;
    assert_eq!(p_zero.status.code(), Some(1), "{p_zero}");

    let p_bad_raw = sandbox.run(&[
        "search", "(((", "--unit", "passage", "--raw", "--path", &path,
    ])?;
    assert_eq!(p_bad_raw.status.code(), Some(2), "{p_bad_raw}");

    let p_porter_fb = sandbox.run(&[
        "search",
        "purchased zzzznonexistent",
        "--unit",
        "passage",
        "--stem",
        "--relaxed",
        "--hops",
        "1",
        "--entities",
        "--min-score",
        "0.05",
        "--passages",
        "2",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(p_porter_fb.status.success(), "{p_porter_fb}");

    let match_trunc = sandbox.run(&[
        "match",
        "telemetry",
        "-C",
        "1",
        "--with-heading",
        "--show-meta",
        "--sort",
        "recent",
        "--max-bytes",
        "90",
        "--path",
        &path,
    ])?;
    assert!(match_trunc.status.success(), "{match_trunc}");

    // Plain path-mode & lines-mode `--max-bytes` truncation + plain-text `map --entity` with hits.
    let match_paths_trunc =
        sandbox.run(&["match", "telemetry", "--max-bytes", "10", "--path", &path])?;
    assert!(match_paths_trunc.status.success(), "{match_paths_trunc}");
    let match_lines_trunc = sandbox.run(&[
        "match",
        "telemetry",
        "--lines",
        "--max-bytes",
        "35",
        "--path",
        &path,
    ])?;
    assert!(match_lines_trunc.status.success(), "{match_lines_trunc}");

    fs::write(
        root.join("sub/multi_chunk.md"),
        "---\ntitle: Multi Chunk\nevent_date: '2024-04-04'\n---\n\n\
         ## Part A\nlegacy-aggregator telemetry alpha beacon.\n\n\
         ## Part B\nlegacy-aggregator telemetry beta beacon.\n",
    )?;
    let p_two_chunks = sandbox.run(&[
        "search",
        "legacy-aggregator telemetry",
        "--unit",
        "passage",
        "--passages",
        "2",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(p_two_chunks.status.success(), "{p_two_chunks}");

    let map_ent_txt = sandbox.run(&["map", "--entity", "legacy-aggregator", "--path", &path])?;
    assert!(map_ent_txt.status.success(), "{map_ent_txt}");
    assert!(map_ent_txt.stdout.contains("sub/multi_chunk.md:"));

    let read_bad = sandbox.run(&["read", "--range", "sub/bad.md", "1:2", "--path", &path])?;
    assert_eq!(read_bad.status.code(), Some(2), "{read_bad}");
    Ok(())
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "integration test creates temporary fixture pages in sandbox"
)]
fn conversation_facets_blend_chronological_resolve_dates_and_auto_as_of() -> TestResult {
    let sandbox = Sandbox::new()?;
    let root = sandbox.work().join("wiki");
    let path = root.display().to_string();

    let init = sandbox.run(&["init", "--path", &path])?;
    assert!(init.status.success(), "{init}");
    fs::create_dir_all(root.join("sessions"))?;

    let noisy_commute = "commute ".repeat(90);
    fs::write(
        root.join("sessions/s01.md"),
        format!(
            "---\nname: sessions/s01\ntitle: '2023-05-01 — Session 1'\nevent_date: '2023-05-01'\nevent_at: '2023-05-01T10:00:00Z'\n---\n\n\
             # 2023-05-01 — Session 1\n\n\
             Session timestamp: 2023-05-01T10:00:00Z\n\n\
             user: My daily commute takes 45 minutes by train. I also bought a Breville coffee maker three weeks ago.\n\
             assistant: Great! Here is a very long guide about {noisy_commute} routines.\n"
        ),
    )?;
    fs::write(
        root.join("sessions/s02.md"),
        "---\nname: sessions/s02\ntitle: '2023-05-20 — Session 2'\nevent_date: '2023-05-20'\nevent_at: '2023-05-20T14:00:00Z'\n---\n\n\
         # 2023-05-20 — Session 2\n\n\
         Session timestamp: 2023-05-20T14:00:00Z\n\n\
         user: Yesterday my KitchenAid stand mixer suffered a motor malfunction.\n\
         assistant: Sorry to hear about the KitchenAid stand mixer.\n",
    )?;
    fs::write(
        root.join("sessions/s03.md"),
        "---\nname: sessions/s03\ntitle: '2024-03-10 — Job Early'\nevent_date: '2024-03-10'\nevent_at: '2024-03-10T09:00:00Z'\n---\n\n\
         # 2024-03-10 — Job Early\n\n\
         user: My employment status is Staff Engineer at Horizon Labs.\n\
         assistant: Congrats on Horizon Labs!\n",
    )?;
    fs::write(
        root.join("sessions/s04.md"),
        "---\nname: sessions/s04\ntitle: '2025-11-01 — Job Later'\nevent_date: '2025-11-01'\nevent_at: '2025-11-01T09:00:00Z'\n---\n\n\
         # 2025-11-01 — Job Later\n\n\
         user: I updated my employment status to Principal Architect at Orion Systems.\n\
         assistant: Exciting move to Orion Systems!\n",
    )?;

    let upd = sandbox.run(&["update", "--path", &path])?;
    assert!(upd.status.success(), "{upd}");

    // 1. --conversation + --turn-budget + --resolve-dates preserves concise user fact & date anchors.
    let conv = sandbox.run(&[
        "search",
        "daily commute minutes",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--turn-budget",
        "360",
        "--resolve-dates",
        "--show-meta",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(conv.status.success(), "{conv}");
    let conv_json: Value = serde_json::from_str(&conv.stdout)?;
    let results = conv_json["results"].as_array().expect("results array");
    assert!(!results.is_empty());
    let first_text = results[0]["passages"][0]["text"].as_str().expect("text");
    assert!(
        first_text.contains("45 minutes"),
        "conversation mode must preserve concise user turn over verbose assistant reply: {first_text}"
    );
    assert_eq!(
        results[0]["meta"]["event_date"].as_str(),
        Some("2023-05-01")
    );
    let resolved = results[0]["passages"][0]["resolved_dates"]
        .as_array()
        .expect("resolved_dates array");
    assert!(
        resolved
            .iter()
            .any(|r| r["phrase"] == "three weeks ago" && r["date"] == "2023-04-10"),
        "expected three weeks ago -> 2023-04-10 in {resolved:?}"
    );

    // 2. --facets + --order chronological pulls both sides of a comparison query in earliest->latest order.
    let facets = sandbox.run(&[
        "search",
        "Which happened first, buying the coffee maker or the stand mixer malfunction?",
        "--unit",
        "passage",
        "--blend",
        "--facets",
        "--conversation",
        "--order",
        "chronological",
        "--resolve-dates",
        "--show-meta",
        "--limit",
        "2",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(facets.status.success(), "{facets}");
    let f_json: Value = serde_json::from_str(&facets.stdout)?;
    let f_res = f_json["results"].as_array().expect("results array");
    assert_eq!(
        f_res.len(),
        2,
        "must retrieve both distinct event sessions: {f_json}"
    );
    assert_eq!(f_res[0]["path"].as_str(), Some("sessions/s01.md"));
    assert_eq!(f_res[1]["path"].as_str(), Some("sessions/s02.md"));
    let s2_resolved = f_res[1]["passages"][0]["resolved_dates"]
        .as_array()
        .expect("s02 resolved_dates");
    assert!(
        s2_resolved
            .iter()
            .any(|r| r["phrase"] == "yesterday" && r["date"] == "2023-05-19"),
        "expected yesterday -> 2023-05-19 in {s2_resolved:?}"
    );

    // 3. --auto-as-of strictly filters out post-cutoff sessions (2025-11-01) for historical state query.
    let hist = sandbox.run(&[
        "search",
        "What was my employment status as of June 1, 2024?",
        "--unit",
        "passage",
        "--blend",
        "--stem",
        "--facets",
        "--auto-as-of",
        "--order",
        "chronological",
        "--show-meta",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(hist.status.success(), "{hist}");
    let h_json: Value = serde_json::from_str(&hist.stdout)?;
    let h_paths: Vec<&str> = h_json["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(
        h_paths.contains(&"sessions/s03.md"),
        "must include pre-cutoff s03: {h_paths:?}"
    );
    assert!(
        !h_paths.contains(&"sessions/s04.md"),
        "must exclude post-cutoff s04: {h_paths:?}"
    );

    // 4. --turn-budget 0 rejected with exit code 2.
    let bad_budget = sandbox.run(&[
        "search",
        "commute",
        "--conversation",
        "--turn-budget",
        "0",
        "--path",
        &path,
    ])?;
    assert_eq!(bad_budget.status.code(), Some(2), "{bad_budget}");

    // 5. Default plain search JSON omits all opt-in evidence/retrieval fields.
    let plain = sandbox.run(&["search", "Horizon", "--json", "--path", &path])?;
    assert!(plain.status.success(), "{plain}");
    assert!(!plain.stdout.contains("resolved_dates"));
    assert!(!plain.stdout.contains("\"role\""));

    Ok(())
}

/// Checks focused opt-in retrieval features: same-day `today` grounding,
/// `--temporal-intent` (`on <date>` rank-1 focus + zero post-cutoff leakage for
/// `by`/`before`), `--focused` multi-window clipping, `--order adaptive`,
/// `--support-aware`, `--outline`, and `--context-budget` validation.
#[test]
fn temporal_intent_focused_adaptive_support_and_outline() -> TestResult {
    let sandbox = Sandbox::new()?;
    let filler = "Unrelated background discussion about routine paperwork. ".repeat(35);
    let long_case_turn = format!(
        "user: Let us discuss Acme v Northwind Holdings Ltd. {filler} \
         The construction of the warehouse facility began in 2014 under the builder contract. {filler}\n\
         assistant: Noted the 2014 construction start.\n"
    );
    let root = make_wiki(
        &sandbox,
        &[
            (
                "sessions/s01.md",
                "---\ntitle: 2022-01-15 — Reading\nevent_date: '2022-01-15'\ntags: [books]\n---\n\n\
                 user: I just finished reading The Glass Harbor today!\n\
                 assistant: Wonderful book.\n",
            ),
            (
                "sessions/s02.md",
                "---\ntitle: 2029-11-18 — Film Discussion\nevent_date: '2029-11-18'\ntags: [films]\n---\n\n\
                 user: Elena Vance expressed excitement about documentary films for historical storytelling.\n\
                 assistant: Great enthusiasm.\n",
            ),
            (
                "sessions/s03.md",
                "---\ntitle: 2031-01-10 — Pre-Move Income\nevent_date: '2031-01-10'\ntags: [finance]\n---\n\n\
                 user: Marcus Hale earns 2500 credits monthly income before any changes.\n\
                 assistant: Recorded.\n",
            ),
            (
                "sessions/s04.md",
                "---\ntitle: 2037-06-15 — Future Income\nevent_date: '2037-06-15'\ntags: [finance]\n---\n\n\
                 user: Marcus Hale now earns $7,000 monthly income in 2037.\n\
                 assistant: Great raise.\n",
            ),
            (
                "sessions/s05.md",
                &format!(
                    "---\ntitle: 2023-05-10 — Legal Case\nevent_date: '2023-05-10'\ntags: [legal]\n---\n\n{long_case_turn}"
                ),
            ),
        ],
    )?;
    let path = root.display().to_string();

    // 1. Same-day `today` resolution against session timestamp (`2022-01-15`).
    let today = sandbox.run(&[
        "search",
        "When did I finish reading The Glass Harbor?",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--resolve-dates",
        "--show-meta",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(today.status.success(), "{today}");
    let t_json: Value = serde_json::from_str(&today.stdout)?;
    let t_dates = t_json["results"][0]["passages"][0]["resolved_dates"]
        .as_array()
        .expect("resolved_dates");
    assert!(
        t_dates
            .iter()
            .any(|r| r["phrase"] == "today" && r["date"] == "2022-01-15"),
        "expected today -> 2022-01-15 in {t_dates:?}"
    );

    // 2. `--temporal-intent` + `--order adaptive` keeps `on <date>` session at Rank #1
    //    and strictly respects `--tag` on the date-window channel.
    let on_date = sandbox.run(&[
        "search",
        "Did Elena Vance discuss documentary films on Nov 18, 2029?",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--temporal-intent",
        "--order",
        "adaptive",
        "--show-meta",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(on_date.status.success(), "{on_date}");
    let od_json: Value = serde_json::from_str(&on_date.stdout)?;
    assert_eq!(
        od_json["results"][0]["path"].as_str(),
        Some("sessions/s02.md"),
        "exact on-date session must rank #1 without chronological burial: {od_json}"
    );
    let on_date_wrong_tag = sandbox.run(&[
        "search",
        "Did Elena Vance discuss documentary films on Nov 18, 2029?",
        "--tag",
        "finance",
        "--unit",
        "passage",
        "--blend",
        "--temporal-intent",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(
        !on_date_wrong_tag.stdout.contains("sessions/s02.md"),
        "date-window channel must respect --tag filter: {}",
        on_date_wrong_tag.stdout
    );

    // 3. `--temporal-intent` blocks post-cutoff 2037 income on `before ... on 2031-02-01`.
    let before_q = sandbox.run(&[
        "search",
        "What was Marcus Hale's monthly income before the move on 2031-02-01?",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--temporal-intent",
        "--order",
        "adaptive",
        "--show-meta",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(before_q.status.success(), "{before_q}");
    let bq_json: Value = serde_json::from_str(&before_q.stdout)?;
    let bq_paths: Vec<&str> = bq_json["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(bq_paths.contains(&"sessions/s03.md"), "{bq_paths:?}");
    assert!(
        !bq_paths.contains(&"sessions/s04.md"),
        "must not leak 2037 session past 2031-02-01 cutoff: {bq_paths:?}"
    );

    // 4. `--focused` multi-window clipping preserves BOTH entity (`Northwind`) and distant year (`2014`).
    let clipped = sandbox.run(&[
        "search",
        "In our previous conversation about Acme v Northwind Holdings Ltd, remind me what year the construction began?",
        "--unit",
        "passage",
        "--blend",
        "--conversation",
        "--focused",
        "--turn-budget",
        "600",
        "--order",
        "adaptive",
        "--show-meta",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(clipped.status.success(), "{clipped}");
    let c_json: Value = serde_json::from_str(&clipped.stdout)?;
    assert_eq!(
        c_json["results"][0]["path"].as_str(),
        Some("sessions/s05.md")
    );
    let p_text = c_json["results"][0]["passages"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(p_text.contains("Northwind"), "missing entity: {p_text}");
    assert!(p_text.contains("2014"), "missing distant year: {p_text}");

    // 5. Invalid `--context-budget 0` and invalid `--reference-date` rejected with exit code 2.
    let bad_ctx = sandbox.run(&[
        "search",
        "Harbor",
        "--conversation",
        "--context-budget",
        "0",
        "--path",
        &path,
    ])?;
    assert_eq!(bad_ctx.status.code(), Some(2), "{bad_ctx}");

    let bad_ref = sandbox.run(&[
        "search",
        "Harbor",
        "--temporal-intent",
        "--reference-date",
        "not-a-date",
        "--path",
        &path,
    ])?;
    assert_eq!(bad_ref.status.code(), Some(2), "{bad_ref}");

    Ok(())
}

/// Verifies default CLI commands never create `.wiki/cache/retrieval.v5.db`,
/// and checks hardening fixes for non-ASCII timezone offsets, huge `-C`,
/// `-m` combined with `--after` across adjacent dated headings, `--max-bytes`
/// truncation exit code, and git-tracked symlink refusal on retrieval v5 paths.
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "integration test creates temporary fixture files and symlinks in sandbox"
)]
fn default_cli_isolation_and_hardening_regressions() -> TestResult {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let sandbox = Sandbox::new()?;
    let root = make_wiki(
        &sandbox,
        &[(
            "notes/timeline.md",
            "---\ntitle: Timeline\ndesc: Multi-year notes.\n---\n\n\
             # Timeline\n\n\
             ## 2022-01-10\n\
             target alpha old\n\
             ## 2024-06-15\n\
             target beta recent\n",
        )],
    )?;
    let path = root.to_string_lossy().into_owned();

    // 1. Default CLI commands must never create retrieval.v5.db.
    for argv in [
        vec!["update", "--path", &path],
        vec!["map", "--path", &path],
        vec!["search", "target", "--path", &path],
        vec!["match", "target", "--lines", "--path", &path],
        vec!["read", "notes/timeline", "--path", &path],
    ] {
        let out = sandbox.run(&argv)?;
        assert!(out.status.success(), "{argv:?} failed: {out}");
    }
    assert!(
        !root.join(".wiki/cache/retrieval.v5.db").exists(),
        "default commands must not create retrieval.v5.db"
    );

    // 2. Non-ASCII UTF-8 timezone suffix must cleanly return exit 2, never panic.
    let bad_tz = sandbox.run(&[
        "search",
        "target",
        "--after",
        "2024-03-17T10:30+😀",
        "--path",
        &path,
    ])?;
    assert_eq!(bad_tz.status.code(), Some(2), "{bad_tz}");

    // 3. Huge -C value must not overflow/OOM-panic.
    let huge_ctx = sandbox.run(&[
        "match",
        "target",
        "-C",
        "9223372036854775807",
        "--path",
        &path,
    ])?;
    assert!(huge_ctx.status.success(), "{huge_ctx}");
    assert!(huge_ctx.stdout.contains("target beta recent"), "{huge_ctx}");

    // 4. -m 1 with --after skips earlier out-of-range section and finds later dated heading.
    let filtered = sandbox.run(&[
        "match",
        "target",
        "-m",
        "1",
        "--after",
        "2024-01-01",
        "--path",
        &path,
    ])?;
    assert!(filtered.status.success(), "{filtered}");
    assert!(filtered.stdout.contains("target beta recent"), "{filtered}");
    assert!(!filtered.stdout.contains("target alpha old"), "{filtered}");

    // 5. --max-bytes smaller than any hit still exits 0 with truncation notice (not exit 1).
    let tiny_budget = sandbox.run(&[
        "search",
        "target",
        "--max-bytes",
        "10",
        "--json",
        "--path",
        &path,
    ])?;
    assert!(tiny_budget.status.success(), "{tiny_budget}");
    assert!(
        tiny_budget.stderr.contains("Output truncated at 10 bytes."),
        "{tiny_budget}"
    );
    let tiny_doc: Value = serde_json::from_str(&tiny_budget.stdout)?;
    assert_eq!(tiny_doc["summary"]["truncated"], true);

    // 6. Sentinel-collision evidence query under a read-only search.v2.db must succeed
    // inside the live snapshot instead of failing on a second connection.
    {
        use std::os::unix::fs::PermissionsExt as _;

        let ro_sandbox = Sandbox::new()?;
        let ro_root = make_wiki(
            &ro_sandbox,
            &[(
                "notes/sentinel.md",
                "---\ntitle: Sentinel\ndesc: Collision check.\n---\n\n\
                 # Sentinel\n\n\
                 Marker \u{E000}\u{00AB}alpha\u{00BB}\u{E001} and sentinelneedle appear here.\n",
            )],
        )?;
        let ro_path = ro_root.to_string_lossy().into_owned();
        let warm = ro_sandbox.run(&["search", "sentinelneedle", "--path", &ro_path])?;
        assert!(warm.status.success(), "{warm}");
        let search_db = ro_root.join(".wiki/cache/search.v2.db");
        fs::set_permissions(&search_db, fs::Permissions::from_mode(0o444))?;
        let collided = ro_sandbox.run(&[
            "search",
            "sentinelneedle",
            "--passages",
            "1",
            "--json",
            "--path",
            &ro_path,
        ])?;
        fs::set_permissions(&search_db, fs::Permissions::from_mode(0o644))?;
        assert!(collided.status.success(), "{collided}");
        let collided_doc: Value = serde_json::from_str(&collided.stdout)?;
        assert_eq!(collided_doc["results"].as_array().map(Vec::len), Some(1));

        // 7. Read-only retrieval.v5.db must not be unlinked; queries serve safely via temp DB.
        let warm_v5 = ro_sandbox.run(&[
            "search",
            "sentinelneedle",
            "--unit",
            "passage",
            "--path",
            &ro_path,
        ])?;
        assert!(warm_v5.status.success(), "{warm_v5}");
        let v5_db = ro_root.join(".wiki/cache/retrieval.v5.db");
        let before_ino = std::os::unix::fs::MetadataExt::ino(&fs::symlink_metadata(&v5_db)?);
        fs::set_permissions(&v5_db, fs::Permissions::from_mode(0o444))?;
        let ro_v5 = ro_sandbox.run(&[
            "search",
            "sentinelneedle",
            "--unit",
            "passage",
            "--json",
            "--path",
            &ro_path,
        ])?;
        let after_ino = std::os::unix::fs::MetadataExt::ino(&fs::symlink_metadata(&v5_db)?);
        fs::set_permissions(&v5_db, fs::Permissions::from_mode(0o644))?;
        assert!(ro_v5.status.success(), "{ro_v5}");
        assert_eq!(
            before_ino, after_ino,
            "read-only retrieval.v5.db must never be unlinked"
        );

        // 8. Untracked symlink at .wiki/cache/retrieval.v5.db must be refused (exit 2).
        let link_sandbox = Sandbox::new()?;
        let link_root = make_wiki(
            &link_sandbox,
            &[(
                "notes/a.md",
                "---\ntitle: A\ndesc: Sample.\n---\n\n# A\n\nneedle\n",
            )],
        )?;
        let link_path = link_root.to_string_lossy().into_owned();
        let decoy = link_sandbox.work().join("decoy_untracked.db");
        fs::write(&decoy, "")?;
        fs::create_dir_all(link_root.join(".wiki/cache"))?;
        symlink(&decoy, link_root.join(".wiki/cache/retrieval.v5.db"))?;
        let refused_untracked = link_sandbox.run(&[
            "search", "needle", "--unit", "passage", "--path", &link_path,
        ])?;
        assert_eq!(
            refused_untracked.status.code(),
            Some(2),
            "{refused_untracked}"
        );
    }

    // 9. Git-tracked symlink at .wiki/cache/retrieval.v5.db must be refused (exit 2).
    let outside = sandbox.work().join("outside.db");
    fs::write(&outside, "")?;
    fs::create_dir_all(root.join(".wiki/cache"))?;
    symlink(&outside, root.join(".wiki/cache/retrieval.v5.db"))?;
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status()?;
    assert!(init.success());
    let add = Command::new("git")
        .args(["add", "-f", ".wiki/cache/retrieval.v5.db"])
        .current_dir(&root)
        .status()?;
    assert!(add.success());
    let refused = sandbox.run(&["search", "target", "--unit", "passage", "--path", &path])?;
    assert_eq!(refused.status.code(), Some(2), "{refused}");
    let refused_update = sandbox.run(&["update", "--rebuild-retrieval", "--path", &path])?;
    assert_eq!(refused_update.status.code(), Some(2), "{refused_update}");
    let refused_map = sandbox.run(&["map", "--entities", "--path", &path])?;
    assert_eq!(refused_map.status.code(), Some(2), "{refused_map}");

    Ok(())
}
