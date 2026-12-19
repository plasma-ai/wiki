//! Tests for what the parser answers itself: the help pages, the version and
//! the usage errors.

use insta::assert_snapshot;

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks the help of the root and of every public command: v1's commands,
/// options and sentences, each summary without its period, with `-h` and
/// `--help`, `-V`, the global options, `completion` and the `help` command,
/// and without typer's `--install-completion` and `--show-completion`,
/// which the binary does not have.
#[test]
fn help_holds_the_commands_options_and_sentences() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["--help"])?, @"
    Wiki command-line interface

    Usage: wiki [OPTIONS] <COMMAND>

    Commands:
      install     Install the wiki skill for Claude Code and Codex
      init        Initialize a wiki with a root _index.md file
      config      Install or refresh the Obsidian integration config
      read        Return content for a named wiki entry
      search      Search wiki pages through ranked full-text retrieval
      match       Match wiki content lines against a regex pattern
      update      Update wiki files
      new         Create an indexed folder with an authored desc and content
      lint        Check wiki health
      map         Print a compact tree overview of the wiki
      completion  Print a shell completion script
      help        Print this message or the help of the given subcommand(s)

    Options:
      -V, --version  Show the version and exit
      -h, --help     Show this message and exit

    Global Options:
          --color <WHEN>  Control when output is colored [default: auto] [possible values: auto, always, never]
      -q, --quiet         Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["install", "--help"])?, @"
    Install the wiki skill for Claude Code and Codex

    Copies the bundled skill into the Claude (.claude/skills) and Codex (.agents/skills) skill directories. Targets your home directory by default, or the current project with --project. --link symlinks the skill instead of copying it, for an editable install, where source edits apply without re-installing.

    Usage: wiki install [OPTIONS]

    Options:
          --project
              Install the skill in cwd rather than home directory

          --link
              Symlink the bundled skill instead of copying (requires the package files on disk, e.g. an editable install), so source edits apply without re-installing

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["init", "--help"])?, @r#"
    Initialize a wiki with a root _index.md file

    The wiki name defaults to the project (cwd) name, or the --path folder name. By default the naming policy is lenient (only structural characters, a leading dot, and the reserved _index stem are rejected); stricter rules are opt-in per wiki via naming.validate in .wiki/settings.json, which --settings seeds at creation. The wiki is created at {cwd}/wiki/ when no --path is given. An existing wiki keeps its settings: when --settings names something else, one stderr line says it was not applied, and the exit code stays 0.

    Usage: wiki init [OPTIONS] [name]

    Arguments:
      [name]
              Wiki name (must satisfy the configured naming policy, lenient by default). Defaults to the project (cwd) name, or the --path folder name

    Options:
          --path <PATH>
              Wiki root directory. Defaults to {cwd}/wiki/

          --settings <SETTINGS>
              Initial .wiki/settings.json contents, as a JSON object (e.g. {"naming": {"validate": ["ascii", "identifier"]}})

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    "#);
    assert_snapshot!(sandbox.run(&["config", "--help"])?, @"
    Install or refresh the Obsidian integration config

    Copies .wiki/obsidian/ into .obsidian/ (downloading pinned plugin code), copies the bundled Wiki Root Links plugin from the package and enables it, seeds Obsidian's new-link format (newLinkFormat: absolute in .obsidian/app.json) when the vault has none (a value you have chosen stands), restores a missing .wiki/settings.json ({}), registers the git merge driver in the repo's local config, and maps it in .gitattributes -- **/_index.md at the repo root, *.md in the wiki root -- skipping a file with pending edits (you commit both yourself). Run once per clone. Exits 0 even when a plugin download fails -- download failures are stderr warnings (re-run online to finish setup), never the exit code. A missing .wiki/settings.json that git still holds is not restored: the command stops and says to restore it from git.

    Usage: wiki config [OPTIONS]

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["map", "--help"])?, @r#"
    Print a compact tree overview of the wiki

    --stat sizes the dump instead of printing it -- the cheap probe before dumping a large wiki.

    Usage: wiki map [OPTIONS] [NAME]

    Arguments:
      [NAME]
              Restrict scope to named subtree (relative path)

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

          --depth <INTEGER>
              Maximum tree depth (0 means top-level only)

          --desc
              Show descriptions from parent index.  [default: desc]

          --no-desc
              Show descriptions from parent index

          --desc-limit <INTEGER>
              Max characters per description (defaults to the map.desc_limit setting, else untruncated); -1 disables truncation

          --category <CATEGORY>
              Comma-separated categories (empty string for uncategorized only)

          --markdown
              Show only markdown or non-markdown entries (folders always shown)

          --no-markdown
              Show only markdown or non-markdown entries (folders always shown)

          --words
              Show word counts -- "(page)" for a page, "(page/tree)" for a folder (its index and its whole subtree), k/m-abbreviated past a thousand; cached under .wiki/cache/.  [default: words]

          --no-words
              Show word counts -- "(page)" for a page, "(page/tree)" for a folder (its index and its whole subtree), k/m-abbreviated past a thousand; cached under .wiki/cache/

          --stat
              Print a one-line size summary of the rendered tree (lines, chars, words) instead of the tree itself

          --entities
              List extracted entities from the derived retrieval v5 cache

          --topics
              List corpus-weighted topics from the derived retrieval v5 cache

          --entity <NAME>
              Inspect mentions of one entity from the derived retrieval v5 cache

          --limit <INTEGER>
              Maximum number of entities or topics to return (at least 1)

          --after <DATE>
              Include entity/topic mentions on or after this ISO-8601 date

          --before <DATE>
              Include entity/topic mentions strictly before this ISO-8601 date

          --json
              Emit structured JSON for --entities, --entity, or --topics

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    "#);
    assert_snapshot!(sandbox.run(&["read", "--help"])?, @"
    Return content for a named wiki entry

    Prints the content verbatim with no appended newline, so redirected output round-trips byte-for-byte for LF files (reads normalize CRLF); a slice keeps the frontmatter and appends a trailing newline.

    Usage: wiki read [OPTIONS] [NAME]...

    Arguments:
      [NAME]...
              File or directory path(s) to read (relative to wiki root)

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

      -l, --lines <LINES>
              Slice the body by line range (0-indexed half-open; e.g. n:m, n:, :m)

      -w, --words <WORDS>
              Slice the body by word range (0-indexed half-open; e.g. n:m, n:, :m)

      -c, --chars <CHARS>
              Slice the body by character range (0-indexed half-open; e.g. n:m, n:, :m)

          --range <PATH> <FIRST:LAST>
              Read a 1-based inclusive physical line range from PATH (repeatable)

          --json
              Emit structured JSON results (for single or batched reads)

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["search", "--help"])?, @"
    Search wiki pages through ranked full-text retrieval

    The derived FTS5 index refreshes incrementally before each query. Follows the grep convention: a match exits 0, no match prints a notice on stderr and exits 1, and an error (invalid query, no resolvable wiki) exits 2, so scripts should branch on the exit code rather than parse the output.

    Usage: wiki search [OPTIONS] <QUERY> [NAME]

    Arguments:
      <QUERY>
              Terms to search, combined with AND by default

      [NAME]
              Restrict scope to named subtree (relative path)

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

          --limit <INTEGER>
              Maximum number of ranked pages to return (at least 1; defaults to 10)

          --tag <TAG>
              Require a frontmatter tag token

          --prefix
              Treat the final query term as a prefix

          --raw
              Interpret the query as raw FTS5 syntax

          --relaxed
              Try strict AND first, falling back to stopword-filtered OR on zero hits

          --any
              Combine query terms with stopword-filtered OR immediately

          --snippet-tokens <INTEGER>
              Tokens per snippet or passage window (1-64; defaults to 12)

          --candidates <INTEGER>
              Internal BM25 candidate pool depth before filtering (at least 1)

          --passages <INTEGER>
              Extract up to N distinct evidence passages per matching page

          --section
              Return the enclosing Markdown section for each hit

          --with-heading
              Include the nearest enclosing Markdown heading and line number

          --show-meta
              Include page title and event/created/updated metadata

          --min-score <FLOAT>
              Minimum normalized relevance score in [0.0, 1.0]

          --after <DATE>
              Include entries on or after this ISO-8601 date or timestamp

          --before <DATE>
              Include entries strictly before this ISO-8601 date or timestamp

          --as-of <TIME>
              Include only versions known by this date or timestamp (uses retrieval v5)

          --changed-since <TIME>
              Include only pages modified on or after this date or timestamp (uses retrieval v5)

          --current-only
              Exclude pages explicitly superseded within the active snapshot (uses retrieval v5)

          --unit <UNIT>
              Retrieval unit: whole page (default) or sub-document passage (uses retrieval v5)

              Possible values:
              - page:    Whole-page retrieval against `.wiki/cache/search.v2.db` (default)
              - passage: Sub-document passage retrieval against `.wiki/cache/retrieval.v5.db`

          --stem
              Enable secondary Porter-stemmed FTS5 retrieval (uses retrieval v5)

          --neighbors <INTEGER>
              Include N adjacent passages before and after each hit (uses retrieval v5)

          --hops <INTEGER>
              Bounded structural graph expansion hops (0-2; uses retrieval v5)

          --entities
              Include entity co-mention neighbors during graph expansion (uses retrieval v5)

          --snapshot <ID>
              Query an immutable retrieval v5 snapshot directly without walking disk

          --blend
              Run single-process strict AND + disjunctive OR passage union (uses retrieval v5)

          --facets
              Decompose compound queries into lexical facets with submodular coverage (uses retrieval v5)

          --conversation
              Reconstruct complete, speaker-balanced conversational turns around matched spans (uses retrieval v5)

          --turn-budget <INTEGER>
              Maximum character budget per page in --conversation mode (default 4000)

          --order <ORDER>
              Presentation ordering of selected top-K hits: relevance (default), chronological, or adaptive (uses retrieval v5)

              Possible values:
              - relevance:     Highest fused relevance score first (default)
              - chronological: Select top-K by relevance, then sort chronologically (`earliest -> latest`)
              - adaptive:      Relevance-first for direct recall/preferences; chronological for temporal, ordering, state-update, and multi-event queries

          --resolve-dates
              Attach deterministic relative-date anchors resolved against passage timestamps (uses retrieval v5)

          --auto-as-of
              Automatically apply explicit historical cutoffs (as of / up to <date>) from the query (uses retrieval v5)

          --focused
              Enable IDF-weighted focused turn selection, adaptive mega-session anchors, and multi-window clipping (uses retrieval v5)

          --reference-date <DATE>
              Query reference date or timestamp for relative temporal planning (uses retrieval v5)

          --temporal-intent
              Enable multi-mode temporal query planning (as of / by / before / on / after / between; uses retrieval v5)

          --support-aware
              Downweight identity-only or graph-only hits lacking requested attribute term support (uses retrieval v5)

          --outline
              Add deterministic budgeted chronological outlines for ordering and summarization queries (uses retrieval v5)

          --context-budget <INTEGER>
              Rank-decayed total character budget across delivered hits in --conversation mode (uses retrieval v5)

          --max-bytes <INTEGER>
              Maximum serialized output size in bytes (at least 1)

          --json
              Emit structured JSON results

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["match", "--help"])?, @"
    Match wiki content lines against a regex pattern

    Follows the grep convention: a match exits 0, no match prints a notice on stderr and exits 1, and an error (invalid regex, no resolvable wiki) exits 2, so scripts should branch on the exit code rather than parse the output.

    Usage: wiki match [OPTIONS] <PATTERN> [NAME]

    Arguments:
      <PATTERN>
              Regex pattern to match

      [NAME]
              Restrict scope to named subtree (relative path)

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

      -f, --field <FIELD>
              Comma-separated frontmatter fields to match

      -i, --ignore-case
              Case-insensitive matching

      -a, --all
              Include non-markdown files in the match

          --lines
              Show matching lines with line numbers

          --lineno
              Show file paths with line numbers (no content)

      -C, --context <INTEGER>
              Show N lines of leading and trailing context around each match (implies --lines)

      -B, --before-context <INTEGER>
              Show N lines of leading context before each match (implies --lines)

      -A, --after-context <INTEGER>
              Show N lines of trailing context after each match (implies --lines)

      -m, --max-count <INTEGER>
              Stop after N matching lines per file (at least 1)

          --with-heading
              Show the nearest enclosing Markdown heading for each match group

          --show-meta
              Show page date and title once per match group

          --sort <SORT>
              Order match groups by walk order or event recency

              Possible values:
              - walk:   Preserve walk order (default)
              - recent: Order by event date descending, undated last

          --after <DATE>
              Include matches on or after this ISO-8601 date or timestamp

          --before <DATE>
              Include matches strictly before this ISO-8601 date or timestamp

          --max-bytes <INTEGER>
              Maximum serialized output size in bytes (at least 1)

          --normalize-flags
              Strip redundant standalone (?i) inline flags when -i/--ignore-case is set

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["update", "--help"])?, @"
    Update wiki files

    Rewrites whatever drifted from the generated form: index links, frontmatter fields, and CRLF line endings. Restores a missing .wiki/settings.json ({}) and prunes broken links, announcing each removal. Narrations condense to one count line per category by default, a lone skip keeping its own line, which names the file; --full prints every line. Exits 0 after a successful run; with --check, writes nothing and exits 1 when changes are pending, and a command error exits 2 -- so a gate reading --check's 1 as pending drift never reads a failed run as one. A missing .wiki/settings.json that git still holds is not restored: the command stops and says to restore it from git.

    Usage: wiki update [OPTIONS] [NAME]

    Arguments:
      [NAME]
              Restrict scope to named subtree (relative path)

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

          --check
              Report files that would change without writing them

          --full
              Print every narration line instead of per-category counts

          --count
              Print one line per narration category: its count, or a lone skip (the default)

          --rebuild-retrieval
              Rebuild the opt-in retrieval v5 cache (chunks, Porter FTS, anchors, graph)

          --snapshot
              Publish an immutable retrieval v5 snapshot and print its ID on stdout

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    assert_snapshot!(sandbox.run(&["new", "--help"])?, @"
    Create an indexed folder with an authored desc and content

    The generator for deliberate index creation: it refuses to emit without both inputs, since descriptions and content are authored, never auto-stubbed -- a mechanically generated adoption lands lint-complete instead of hiding a hand-fill step. Creates the folder when missing (an existing folder of raw files is the expected shape; the parent must already be indexed), writes its _index.md carrying the desc and content, and runs a scoped update on the parent folder so the new row -- desc included -- wires in the same pass. The sweep covers the parent's whole subtree (the entire wiki for a top-level folder), so pending maintenance in that scope -- adoptions, prunes -- lands in the same run.

    Usage: wiki new [OPTIONS] --desc <DESC> --content <CONTENT> <NAME>

    Arguments:
      <NAME>
              Folder to create and index (relative path below the wiki root)

    Options:
          --path <PATH>
              Wiki root directory. Defaults to the enclosing wiki root (the ancestor declaring .wiki/settings.json, else the outermost _index.md chain), else {cwd}/wiki/

          --desc <DESC>
              Authored description for the index frontmatter

          --content <CONTENT>
              Authored content for the section below the *** delimiter

      -h, --help
              Show this message and exit

    Global Options:
          --color <WHEN>
              Control when output is colored

              [default: auto]
              [possible values: auto, always, never]

      -q, --quiet
              Print no status messages or hints
    ");
    Ok(())
}

/// Checks that `-h` prints what `--help` prints, on the root and on every
/// command, as v1's two names of one option do.
#[test]
fn short_help_prints_the_long_help_page() -> TestResult {
    let sandbox = Sandbox::new()?;
    for command in [&[][..], &["install"], &["map"], &["read"], &["_probe"]] {
        let short = sandbox.run(&[command, &["-h"]].concat())?;
        let long = sandbox.run(&[command, &["--help"]].concat())?;
        assert_eq!(short.to_string(), long.to_string(), "{command:?}");
    }
    Ok(())
}

/// Checks that the `help` command prints the page `--help` prints, of the
/// root and of the command it names.
#[test]
fn the_help_command_prints_the_help_page() -> TestResult {
    let sandbox = Sandbox::new()?;
    for command in [&[][..], &["install"], &["map"]] {
        let named = sandbox.run(&[&["help"], command].concat())?;
        let flag = sandbox.run(&[command, &["--help"]].concat())?;
        assert_eq!(named.to_string(), flag.to_string(), "{command:?}");
    }
    Ok(())
}

/// Checks that a run with no command, bare or with a lone `--`, prints the
/// help page on stderr and exits 2, so it never looks like a run that did
/// something.
#[test]
fn no_command_prints_the_help_page_as_a_usage_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let help = sandbox.run(&["--help"])?;
    for args in [&[][..], &["--"]] {
        let bare = sandbox.run(args)?;
        assert_eq!(bare.status.code(), Some(2), "{bare}");
        assert!(bare.stdout.is_empty(), "{bare}");
        assert_eq!(bare.stderr, help.stdout, "{bare}");
    }
    Ok(())
}

/// Checks that `--version` and `-V` print the bare workspace version, with
/// no name before it, so a script can parse the output as a version, and
/// that it answers before a command is looked up, as v1's eager option does.
#[test]
fn version_prints_the_bare_workspace_version() -> TestResult {
    let sandbox = Sandbox::new()?;
    for args in [
        &["--version"][..],
        &["-V"],
        &["--version", "no-such-command"],
    ] {
        let output = sandbox.run(args)?;
        assert_eq!(output.to_string(), concat!(env!("CARGO_PKG_VERSION"), "\n"));
    }
    Ok(())
}

/// Checks that a command line the parser does not take exits 2 with its
/// message on stderr and nothing on stdout: an unknown command or option,
/// typer's two completion options, which the binary does not have, and the
/// version option after a command.
#[test]
fn an_unknown_argument_is_a_usage_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["no-such-command"])?, @"
    ------- stderr -------
    error: unrecognized subcommand 'no-such-command'

    Usage: wiki [OPTIONS] <COMMAND>

    For more information, try '--help'.
    [exit status: 2]
    ");
    let cases = [
        &["--no-such-option"][..],
        &["--install-completion"],
        &["--show-completion"],
        &["install", "--version"],
        &["install", "--no-such-option"],
    ];
    for args in cases {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert!(output.stdout.is_empty(), "{args:?}: {output}");
        assert!(output.stderr.starts_with("error: "), "{args:?}: {output}");
    }
    Ok(())
}

/// Checks that a flag given twice is taken as given once, as v1's parser
/// takes it: the last of a repeated option wins.
#[test]
fn a_repeated_flag_is_taken() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.run(&["install", "--project", "--project"])?;
    assert_eq!(output.status.code(), Some(0), "{output}");
    let skill = sandbox.work().join(".claude/skills/wiki/SKILL.md");
    assert!(skill.is_file(), "{} should exist", skill.display());
    Ok(())
}

/// Checks that an option whose value cannot open with a dash takes no
/// argument that does as its value: the option is missing its value, a
/// usage error that runs nothing, so `--tag --json` never searches for the
/// tag `--json`. Each such option takes a value that opens with a dash
/// attached after an `=`.
#[test]
fn a_value_that_opens_with_a_dash_is_read_as_an_option() -> TestResult {
    let sandbox = Sandbox::new()?;
    assert_snapshot!(sandbox.run(&["search", "seal", "--tag", "--json"])?, @"
    ------- stderr -------
    error: a value is required for '--tag <TAG>' but none was supplied

    For more information, try '--help'.
    [exit status: 2]
    ");
    // Most commands also fail with exit 2 on the dash value taken as the
    // value, so only clap's message shows that the parser refused it.
    let cases = [
        (
            &["search", "seal", "--limit", "--json"][..],
            "error: a value is required for '--limit <INTEGER>' but none was supplied",
        ),
        (
            &["match", "seal", "--field", "-i"],
            "error: a value is required for '--field <FIELD>' but none was supplied",
        ),
        (
            &["match", "seal", "-f", "-i"],
            "error: a value is required for '--field <FIELD>' but none was supplied",
        ),
        (
            &["map", "--depth", "--stat"],
            "error: a value is required for '--depth <INTEGER>' but none was supplied",
        ),
        (
            &["map", "--category", "--stat"],
            "error: a value is required for '--category <CATEGORY>' but none was supplied",
        ),
        (
            &["map", "--desc-limit", "--stat"],
            "error: a value is required for '--desc-limit <INTEGER>' but none was supplied",
        ),
        (
            &["init", "--settings", "--path", "w"],
            "error: a value is required for '--settings <SETTINGS>' but none was supplied",
        ),
        (
            &["init", "--path", "-w"],
            "error: unexpected argument '-w' found",
        ),
        (
            &["config", "--path", "-w"],
            "error: unexpected argument '-w' found",
        ),
        (
            &["read", "page", "--path", "-w"],
            "error: a value is required for '--path <PATH>' but none was supplied",
        ),
        (
            &["search", "seal", "--path", "-w"],
            "error: unexpected argument '-w' found",
        ),
        (
            &["match", "seal", "--path", "-w"],
            "error: unexpected argument '-w' found",
        ),
        (
            &["update", "--path", "--check"],
            "error: a value is required for '--path <PATH>' but none was supplied",
        ),
        (
            &[
                "new",
                "notes",
                "--desc",
                "D.",
                "--content",
                "C.",
                "--path",
                "-w",
            ],
            "error: unexpected argument '-w' found",
        ),
        (
            &["lint", "--path", "--json"],
            "error: a value is required for '--path <PATH>' but none was supplied",
        ),
        (
            &["map", "--path", "-w"],
            "error: unexpected argument '-w' found",
        ),
    ];
    for (args, message) in cases {
        let output = sandbox.run(args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output}");
        assert!(output.stdout.is_empty(), "{args:?}: {output}");
        assert_eq!(
            output.stderr.split('\n').next(),
            Some(message),
            "{args:?}: {output}"
        );
    }
    // A negative number reaches the range check of a number option.
    assert_snapshot!(sandbox.run(&["map", "--depth", "-1"])?, @"
    ------- stderr -------
    error: Invalid value: --depth must be >= 0.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["search", "seal", "--limit", "-1"])?, @"
    ------- stderr -------
    error: Invalid value: --limit must be >= 1.
    [exit status: 2]
    ");
    assert_snapshot!(sandbox.run(&["read", "page", "--path=-w"])?, @"
    ------- stderr -------
    error: No wiki at: [ROOT]/work/-w (missing .wiki/settings.json and _index.md).
    [exit status: 2]
    ");
    Ok(())
}
