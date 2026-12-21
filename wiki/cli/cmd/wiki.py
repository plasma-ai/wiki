"""Implements ``wiki`` commands."""

from __future__ import annotations

import copy
import functools
import importlib.resources
import json
import pathlib
import shutil
import stat
import subprocess
import sys
import typing
from collections.abc import Callable
from typing import Any, Optional

import typer

import wiki
from wiki.cli.utils import (
    _no_wiki_error,
    command,
    load_wiki_class,
    named_paths,
    parse_int,
    parse_settings,
    parse_slice,
    pattern_hints,
    read_merge_wiring,
    refuse_empty_path,
    refuse_irregular_git_inputs,
    refuse_nested_init,
    require_utf8,
    resolve_wiki,
    resolve_wiki_root,
    skill_targets,
    trust_root,
    write_merge_wiring,
)
from wiki.constants import (
    DEFAULT_SEARCH_LIMIT,
    DEFAULT_WIKI_NAME,
    WIKI_DIR,
    WIKI_INDEX,
    WIKI_SETTINGS,
)
from wiki.core.event import Event
from wiki.core.wiki import (
    ContentControlCharacterEvent,
    ContentEmptyEvent,
    CrlfNoticeEvent,
    DescLongEvent,
    DescMissingEvent,
    DescOverwriteEvent,
    FrontmatterMalformedEvent,
    IndexCreateEvent,
    IndexTruncatedEvent,
    Issue,
    LinkAddEvent,
    LinkFolderMissingEvent,
    LinkPruneEvent,
    LinkStaleEvent,
    NameSkipEvent,
    PageAdoptEvent,
    PathUntrackableEvent,
    RestampEvent,
    Wiki,
    WriteSkipEvent,
    _IndexLinks,
)
from wiki.util.git import _GIT_OPTIONS
from wiki.util.str import diagnostic

__all__ = [
    'version',
    'install',
    'init',
    'config',
    'trust',
    'read',
    'search',
    'match',
    'update',
    'new',
    'lint',
    'map',
    'merge',
]

# resolver for the new command: its name argument is a write target, not a
# scope, so an interior --path refuses rather than silently rebasing the
# target onto the enclosing root
_resolve_refusing_inside = functools.partial(resolve_wiki, inside='refuse')

# manual step: Obsidian gates community plugins behind "Restricted Mode"
_OBSIDIAN_SETUP_HINT = (
    'In Obsidian: Settings -> Community plugins -> turn off Restricted'
    ' Mode, then enable Front Matter Title and Wiki Root Links if needed.'
)

# change categories, as (event class, one, many, check_one, check_many,
# check_line): a notice of the class collapses into the category's count
# line, worded for apply and --check runs; check_line is the notice's own
# line under --check --full, over the event's fields, where the event's
# description words the change as done
_UPDATE_CATEGORIES = [
    (
        IndexCreateEvent,
        'Created 1 new index (fill in its desc)',
        'Created {n} new indexes (fill in their descs)',
        'Would create 1 new index',
        'Would create {n} new indexes',
        'Would create index: {path}',
    ),
    (
        PageAdoptEvent,
        'Adopted 1 bare page (frontmatter added)',
        'Adopted {n} bare pages (frontmatter added)',
        'Would adopt 1 bare page',
        'Would adopt {n} bare pages',
        'Would adopt bare page: {path}',
    ),
    (
        RestampEvent,
        'Restamped 1 file edited since its stamp',
        'Restamped {n} files edited since their stamps',
        'Would restamp 1 file edited since its stamp',
        'Would restamp {n} files edited since their stamps',
        'Would restamp {path}: edited since its updated: stamp',
    ),
    (
        LinkAddEvent,
        'Added 1 new link',
        'Added {n} new links',
        'Would add 1 new link',
        'Would add {n} new links',
        'Would add link: [[{target}|{label}]] in {path}',
    ),
    (
        LinkPruneEvent,
        'Pruned 1 broken link',
        'Pruned {n} broken links',
        'Would prune 1 broken link',
        'Would prune {n} broken links',
        'Would prune link: [[{target}|{label}]] from {path}',
    ),
    (
        DescOverwriteEvent,
        'Overwrote 1 link desc (page frontmatter descs win)',
        'Overwrote {n} link descs (page frontmatter descs win)',
        'Would overwrite 1 link desc (page frontmatter descs win)',
        'Would overwrite {n} link descs (page frontmatter descs win)',
        'Would overwrite desc: [[{target}|{label}]] in {path} (the page'
        ' frontmatter desc wins; edit it in {page})',
    ),
]

# the count row update and lint share for indexed paths this
# machine's git ignores
_PATH_UNTRACKABLE_CATEGORY = (
    PathUntrackableEvent,
    "{n} indexed paths this machine's git ignores; their rows ship where the"
    ' files cannot',
)

# update notice kinds that change no file, as (event class, many): the
# notice is the only record of what it names, so a lone one prints verbatim
# and two or more collapse into the kind's count line
_UPDATE_NOTE_CATEGORIES = [
    _PATH_UNTRACKABLE_CATEGORY,
    (NameSkipEvent, 'Skipped {n} invalid names'),
    (
        WriteSkipEvent,
        'Skipped {n} concurrently-edited files (re-run `wiki update`)',
    ),
    (FrontmatterMalformedEvent, '{n} files with malformed frontmatter'),
    (
        IndexTruncatedEvent,
        '{n} empty or truncated indexes (restore from git or delete to rebuild)',
    ),
]

# lint note kinds that repeat per path, as (event class, many): two or more
# notes of the class collapse into its count line by default, while a lone
# note and a kind with no row print verbatim, so no kind is ever hidden
_LINT_NOTE_CATEGORIES = [
    (DescMissingEvent, '{n} pages need a desc'),
    (DescLongEvent, '{n} long descs'),
    (ContentEmptyEvent, '{n} indexes have empty content'),
    (CrlfNoticeEvent, '{n} files have CRLF line endings; update will normalize'),
    (ContentControlCharacterEvent, '{n} files have control characters in content'),
    (LinkStaleEvent, '{n} stale links'),
    (
        LinkFolderMissingEvent,
        '{n} links.external entries name no folder on this machine; links into'
        ' them are not checked',
    ),
    _PATH_UNTRACKABLE_CATEGORY,
]


def version(app: typer.Typer) -> typer.Typer:
    """Register the root callback: ``--version``, and help for a run with no command."""

    def _version_callback(value: bool) -> None:
        """Print the running ``wiki`` package's version and exit."""
        if value:
            typer.echo(wiki.__version__)
            raise typer.Exit()

    # version flag
    version_help = 'Show the version and exit.'
    version = typer.Option(
        None,
        '--version',
        callback=_version_callback,
        is_eager=True,
        help=version_help,
    )

    # a run with no command reaches this callback, which refuses it with the
    # help page as its usage error; click's no_args_is_help would act only on
    # an empty argument list and leave `wiki --` a bare "Missing command."
    # error; the metavar keeps the usage line naming the command as required,
    # where click would bracket it as optional
    @app.callback(
        invoke_without_command=True,
        subcommand_metavar='COMMAND [ARGS]...',
    )
    def _main(ctx: typer.Context, version: Optional[bool] = version) -> None:
        """Wiki command-line interface."""
        # a run with no command is a usage error whose message is the help page
        if ctx.invoked_subcommand is None:
            usage = ctx.get_help()
            typer.echo(usage, err=True)
            raise typer.Exit(2)

    return app


def install(app: typer.Typer) -> typer.Typer:
    """Register the ``install`` command."""
    # project flag
    project_help = 'Install the skill in cwd rather than home directory.'
    project = typer.Option(False, '--project', help=project_help)
    # link flag
    link_help = (
        'Symlink the bundled skill instead of copying (requires the package'
        ' files on disk, e.g. an editable install), so source edits apply'
        ' without re-installing.'
    )
    link = typer.Option(False, '--link', help=link_help)

    @command(app, 'install')
    def _install(
        project: bool = project,
        link: bool = link,
    ) -> None:
        """Install the wiki skill for Claude Code and Codex.

        Copies the bundled skill into the Claude (.claude/skills) and Codex
        (.agents/skills) skill directories. Targets your home directory by
        default, or the current project with --project. --link symlinks the
        skill instead of copying it, for an editable install, where source
        edits apply without re-installing.
        """
        # collect skills
        skills_dir = importlib.resources.files('wiki').joinpath('skills')
        skills = []
        for skill in skills_dir.iterdir():
            # A link anywhere in the source can point into a tree the
            # install removes. Check every entry, even after finding a file.
            pending = [skill]
            populated = False
            while pending:
                path = pending.pop()
                # is_symlink() can hide a permission error.
                if isinstance(path, pathlib.Path) and stat.S_ISLNK(
                    path.lstat().st_mode
                ):
                    raise ValueError(
                        f'Cannot install the skill: source {str(path)!r} is a symlink.'
                    )
                if path.is_dir():
                    pending.extend(path.iterdir())
                elif path != skill and path.is_file():
                    populated = True
            # an empty tree cannot replace a user's skill of the same name
            if populated:
                skills.append(skill)
        # a symlink needs a real directory to point at; only an on-disk
        # package (an editable install, not a zipped one) provides it
        if link and not isinstance(skills_dir, pathlib.Path):
            raise RuntimeError(
                '--link requires the bundled skill to be a real directory'
                ' (an editable install); a zipped install cannot install'
                ' the skill from the CLI.'
            )
        if not skills:
            return
        # resolve both agents' directories before replacing any skill
        source = skills_dir if isinstance(skills_dir, pathlib.Path) else None
        targets = skill_targets(
            [skill.name for skill in skills], source, project=project
        )
        # copy or link each skill into every target (replaces any prior install)
        for skill in sorted(skills, key=lambda path: path.name):
            for target in targets:
                dest = target / skill.name
                # a new link can also be found under another spelling on a
                # volume that folds case
                if target.resolve() != target:
                    raise ValueError(
                        f'Cannot install the skill: {str(target)!r} changed during installation.'
                    )
                if dest.is_symlink() or dest.is_file():
                    dest.unlink()
                elif dest.is_dir():
                    shutil.rmtree(dest)
                if link:
                    dest.symlink_to(skill)
                    typer.echo(f'Linked {skill.name} -> {dest}.')
                else:
                    shutil.copytree(skill, dest)
                    typer.echo(f'Installed {skill.name} -> {dest}.')

    return app


def init(app: typer.Typer) -> typer.Typer:
    """Register the ``init`` command."""
    # wiki name argument
    name_help = (
        'Wiki name (must satisfy the configured naming policy,'
        ' lenient by default). Defaults to the project (cwd) name,'
        ' or the --path folder name.'
    )
    name = typer.Argument(None, help=name_help)
    # wiki root option
    path_help = 'Wiki root directory. Defaults to {cwd}/wiki/.'
    path = typer.Option(None, '--path', help=path_help)
    # initial settings.json option
    settings_help = (
        'Initial .wiki/settings.json contents, as a JSON object'
        ' (e.g. {"naming": {"validate": ["ascii", "identifier"]}}).'
    )
    settings = typer.Option(None, '--settings', help=settings_help)
    # quiet flag
    quiet_help = 'Suppress the Obsidian hint and other non-error output.'
    quiet = typer.Option(False, '--quiet', help=quiet_help)

    @command(app, 'init')
    def _init(
        name: Optional[str] = name,
        path: Optional[str] = path,
        settings: Optional[str] = settings,
        quiet: bool = quiet,
    ) -> None:
        """Initialize a wiki with a root _index.md file.

        The wiki name defaults to the project (cwd) name, or the --path folder
        name. By default the naming policy is lenient (only structural
        characters, a leading dot, and the reserved _index stem are rejected);
        stricter rules are opt-in per wiki via naming.validate in
        .wiki/settings.json, which --settings seeds at creation. The wiki is
        created at {cwd}/wiki/ when no --path is given. An existing wiki keeps
        its settings: when --settings names something else, one stderr line
        says it was not applied, and the exit code stays 0.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        # resolve wiki root and display name, keeping the path as given for
        # the check of the symlinks on it
        given = path
        if path:
            path = resolve_wiki_root(path)
            name = name or path.name
        else:
            given = DEFAULT_WIKI_NAME
            path = resolve_wiki_root(given)
            name = name or pathlib.Path.cwd().name
        # a name byte no UTF-8 decodes is refused before any work starts
        require_utf8('NAME', name)
        # parse the optional settings JSON
        settings = parse_settings(settings)
        # refuse to scaffold inside an enclosing wiki
        refuse_nested_init(path)
        # don't silently re-run a full update on an existing wiki
        if (path / WIKI_INDEX).is_file():
            if not quiet:
                typer.echo(f'Wiki already initialized at: {path}')
            _echo_unapplied_settings(path, settings)
            return
        # refuse a git file the merge driver's wiring would wait on
        refuse_irregular_git_inputs(path)
        # read the merge driver's wiring before anything is written, so an
        # attributes file it cannot read leaves the tree as it was
        wiring = read_merge_wiring(path)
        # initialize wiki, streaming its notices to stderr; the symlinks the
        # run writes through and what the install of the staged config writes
        # are checked first, on one listing of each repository's links, so a
        # run they would refuse leaves the tree as it was
        wiki = Wiki(path)
        wiki.on_notice = _echo_notice
        listed: _IndexLinks = {}
        wiki._check_links(
            named_paths(given, wiki._named_root), writes='cache', listed=listed
        )
        wiki._check_vault(listed)
        wiki.init(name, settings=settings)
        # materialize Obsidian config (plugins, new-link format seed)
        warnings = wiki.update_config()
        # configure git merge driver
        skipped = write_merge_wiring(wiring)
        if not quiet:
            typer.echo(f'Initialized wiki at: {path}')
        # a settings file that stood before the root index was kept
        _echo_unapplied_settings(path, settings)
        # a .gitattributes with uncommitted changes was left as it stands
        for line in skipped:
            typer.echo(line, err=True)
        # surface soft warnings, else point at the one manual step
        if warnings:
            for warning in warnings:
                typer.echo(warning, err=True)
        # the manual Obsidian step is human-only guidance: TTY only, on
        # stderr, so piped stdout stays parseable
        elif not quiet and sys.stderr.isatty():
            typer.echo('', err=True)
            typer.echo(_OBSIDIAN_SETUP_HINT, err=True)

    return app


def config(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``config`` command."""
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)

    @command(app, 'config')
    def _config(
        path: Optional[str] = path,
    ) -> None:
        """Install or refresh the Obsidian integration config.

        Copies .wiki/obsidian/ into .obsidian/ (downloading pinned plugin
        code), copies the bundled Wiki Root Links plugin from the package
        and enables it, seeds Obsidian's new-link format (newLinkFormat:
        absolute in .obsidian/app.json) when the vault has none (a value
        you have chosen stands), restores a missing .wiki/settings.json
        ({}), registers the git merge driver in the repo's local config,
        and maps it in .gitattributes -- **/_index.md at the repo root,
        *.md in the wiki root -- skipping a file with pending edits (you
        commit both yourself). Run once per clone.
        Exits 0 even when a plugin download fails -- download failures are
        stderr warnings (re-run online to finish setup), never the exit
        code. A missing .wiki/settings.json that git still holds is not
        restored: the command stops and says to restore it from git.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        # resolve the wiki
        wiki = resolve(path)
        # refuse a git file the merge driver's wiring would wait on
        refuse_irregular_git_inputs(wiki._root)
        # read the merge driver's wiring before anything is written, so an
        # attributes file it cannot read leaves the tree as it was
        wiring = read_merge_wiring(wiki._root)
        # merge Obsidian config, streaming notices (the restored-marker
        # line the help text documents) to stderr; the symlinks the run
        # writes through and what the install writes are checked first, on
        # one listing of each repository's links, so a vault they would
        # refuse is left as it was
        wiki.on_notice = _echo_notice
        listed: _IndexLinks = {}
        wiki._check_links(
            named_paths(path, wiki._named_root), writes='settings', listed=listed
        )
        wiki._check_vault(listed)
        warnings = wiki.update_config()
        if warnings:
            for warning in warnings:
                typer.echo(warning, err=True)
        else:
            typer.echo('Updated Obsidian config.')
            # the manual Obsidian step is human-only guidance: TTY only,
            # on stderr, so piped stdout stays parseable
            if sys.stderr.isatty():
                typer.echo('', err=True)
                typer.echo(_OBSIDIAN_SETUP_HINT, err=True)
        # (re)configure git merge driver, naming each .gitattributes left as
        # it stands for its uncommitted changes
        skipped = write_merge_wiring(wiring)
        for line in skipped:
            typer.echo(line, err=True)

    return app


def trust(app: typer.Typer) -> typer.Typer:
    """Register the ``trust`` command."""
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)

    @command(app, 'trust')
    def _trust(
        path: Optional[str] = path,
    ) -> None:
        """Mark a wiki as trusted to run its .wiki/wiki.py hook.

        A .wiki/wiki.py runs code with your privileges, so wiki refuses to
        load one from an untrusted root (any command that resolves the
        wiki). Run this from inside a wiki you trust to record its root in
        ~/.wiki/settings.json; a hookless wiki records trust too (harmless,
        future-proofing a hook added later). Only trust a wiki whose
        contents you have vetted.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        # resolve the root without loading the hook (resolve_wiki_root
        # never execs .wiki/wiki.py), then record it as trusted
        root = resolve_wiki_root(path)
        # trust pre-authorizes arbitrary code, so only a real wiki (declared
        # or at least indexed) may be recorded -- never a typo'd path
        if not ((root / WIKI_SETTINGS).is_file() or (root / WIKI_INDEX).is_file()):
            raise _no_wiki_error(root)
        resolved = trust_root(root)
        hook = resolved / WIKI_DIR / 'wiki.py'
        if hook.is_file():
            typer.echo(f'Trusted wiki: {resolved}')
        else:
            typer.echo(f'Trusted wiki: {resolved} (no {WIKI_DIR}/wiki.py hook present)')

    return app


def read(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``read`` command."""
    # file name argument
    name_help = 'File or directory path to read (relative to wiki root).'
    name = typer.Argument(..., help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # line slice option
    lines_help = 'Slice the body by line range (0-indexed half-open; e.g. n:m, n:, :m).'
    lines = typer.Option(None, '--lines', '-l', help=lines_help)
    # word slice option
    words_help = 'Slice the body by word range (0-indexed half-open; e.g. n:m, n:, :m).'
    words = typer.Option(None, '--words', '-w', help=words_help)
    # char slice option
    chars_help = (
        'Slice the body by character range (0-indexed half-open; e.g. n:m, n:, :m).'
    )
    chars = typer.Option(None, '--chars', '-c', help=chars_help)

    @command(app, 'read')
    def _read(
        name: str = name,
        path: Optional[str] = path,
        lines: Optional[str] = lines,
        words: Optional[str] = words,
        chars: Optional[str] = chars,
    ) -> None:
        """Return content for a named wiki entry.

        Prints the content verbatim with no appended newline, so
        redirected output round-trips byte-for-byte for LF files (reads
        normalize CRLF); a slice keeps the frontmatter and appends a
        trailing newline.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        # validate arguments: the slice units are pairwise exclusive
        if (lines is not None) and (words is not None):
            raise typer.BadParameter('--lines and --words are mutually exclusive.')
        if (lines is not None) and (chars is not None):
            raise typer.BadParameter('--lines and --chars are mutually exclusive.')
        if (words is not None) and (chars is not None):
            raise typer.BadParameter('--words and --chars are mutually exclusive.')
        # parse the one given slice unit, if any (an empty value is a
        # malformed slice, not an absent one)
        ranges = {'lines': lines, 'words': words, 'chars': chars}
        given = {
            on: parse_slice(spec) for on, spec in ranges.items() if spec is not None
        }
        wiki = resolve(path)
        if given:
            on, (start, stop) = next(iter(given.items()))
            content = wiki.read(name=name, start=start, stop=stop, on=on)
        else:
            content = wiki.read(name=name)
        # emit the content verbatim -- an appended newline would break the
        # byte-for-byte round-trip of redirected output
        typer.echo(content, nl=False)

    return app


def search(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``search`` command."""
    # search query argument
    query_help = 'Terms to search, combined with AND by default.'
    query = typer.Argument(..., help=query_help)
    # folder name argument
    name_help = 'Restrict scope to named subtree (relative path).'
    name = typer.Argument(None, help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # result limit option
    limit_help = (
        'Maximum number of ranked pages to return (at least 1; defaults to'
        f' {DEFAULT_SEARCH_LIMIT}).'
    )
    limit = typer.Option(
        None,
        '--limit',
        help=limit_help,
        parser=parse_int,
        metavar='INTEGER',
    )
    # tag filter option
    tag_help = 'Require a frontmatter tag token.'
    tag = typer.Option(None, '--tag', help=tag_help)
    # prefix flag
    prefix_help = 'Treat the final query term as a prefix.'
    prefix = typer.Option(False, '--prefix', help=prefix_help)
    # raw query flag
    raw_help = 'Interpret the query as raw FTS5 syntax.'
    raw = typer.Option(False, '--raw', help=raw_help)
    # json flag
    as_json_help = 'Emit structured JSON results.'
    as_json = typer.Option(False, '--json', help=as_json_help)

    @command(app, 'search')
    def _search(
        query: str = query,
        name: Optional[str] = name,
        path: Optional[str] = path,
        limit: Optional[int] = limit,
        tag: Optional[str] = tag,
        prefix: bool = prefix,
        raw: bool = raw,
        as_json: bool = as_json,
    ) -> None:
        """Search wiki pages through ranked full-text retrieval.

        The derived FTS5 index refreshes incrementally before each query.
        Follows the grep convention: a match exits 0, no match prints a
        notice on stderr and exits 1, and an error (invalid query, no
        resolvable wiki) exits 2, so scripts should branch on the exit
        code rather than parse the output.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        if prefix and raw:
            raise typer.BadParameter('--prefix and --raw are mutually exclusive.')
        if (limit is not None) and (limit < 1):
            raise typer.BadParameter('--limit must be >= 1.')
        # every failure here -- invalid FTS input, an unresolvable wiki or
        # subtree, a refused or broken hook -- is the triple's error leg,
        # which the command wrapper renders and exits 2 on
        wiki = resolve(path)
        # the index refresh writes through no symlink git tracks
        wiki._check_links(
            named_paths(path, wiki._named_root), writes='index', listed={}
        )
        wiki.on_notice = _echo_notice
        matches = wiki.search(
            query,
            name=name,
            limit=limit,
            tag=tag,
            prefix=prefix,
            raw=raw,
        )
        # --json: stdout carries one document whatever the outcome, so a
        # consumer that parses it reads no match as an empty list
        if as_json:
            results = [
                {'path': relpath, 'snippet': snippet, 'score': score}
                for relpath, snippet, score in matches
            ]
            output = json.dumps(results, ensure_ascii=False, indent=2)
            typer.echo(output)
        else:
            for relpath, snippet, score in matches:
                typer.echo(f'{score:>7.3f}  {relpath}\n         {snippet}')
        # grep convention: no-match exits 1 with the notice on stderr, so
        # scripts can distinguish no-match from match by exit code alone
        if not matches:
            typer.echo('No matches found.', err=True)
            raise SystemExit(1)

    return app


def match(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``match`` command."""
    # match pattern argument
    pattern_help = 'Regex pattern to match.'
    pattern = typer.Argument(..., help=pattern_help)
    # folder name argument
    name_help = 'Restrict scope to named subtree (relative path).'
    name = typer.Argument(None, help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # match field option
    field_help = 'Comma-separated frontmatter fields to match.'
    field = typer.Option(None, '--field', '-f', help=field_help)
    # ignore case flag
    ignore_case_help = 'Case-insensitive matching.'
    ignore_case = typer.Option(False, '--ignore-case', '-i', help=ignore_case_help)
    # all files flag
    all_files_help = 'Include non-markdown files in the match.'
    all_files = typer.Option(False, '--all', '-a', help=all_files_help)
    # lines flag
    lines_help = 'Show matching lines with line numbers.'
    lines = typer.Option(False, '--lines', help=lines_help)
    # lineno flag
    lineno_help = 'Show file paths with line numbers (no content).'
    lineno = typer.Option(False, '--lineno', help=lineno_help)

    @command(app, 'match')
    def _match(
        pattern: str = pattern,
        name: Optional[str] = name,
        path: Optional[str] = path,
        field: Optional[str] = field,
        ignore_case: bool = ignore_case,
        all_files: bool = all_files,
        lines: bool = lines,
        lineno: bool = lineno,
    ) -> None:
        """Match wiki content lines against a regex pattern.

        Follows the grep convention: a match exits 0, no match prints a
        notice on stderr and exits 1, and an error (invalid regex, no
        resolvable wiki) exits 2, so scripts should branch on the exit
        code rather than parse the output.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        if lines and lineno:
            raise typer.BadParameter('--lines and --lineno are mutually exclusive.')
        # every failure here -- a bad pattern, an unresolvable wiki or
        # subtree, a refused or broken hook -- is the triple's error leg,
        # which the command wrapper renders and exits 2 on
        wiki = resolve(path)
        # a risky construct draws its line before the pattern runs or is refused
        hints = pattern_hints(pattern)
        for hint in hints:
            typer.echo(hint, err=True)
        wiki.on_notice = _echo_notice
        matches = wiki.match(
            pattern=pattern,
            name=name,
            field=field,
            ignore_case=ignore_case,
            all_files=all_files,
        )
        # grep convention: no-match exits 1 with the notice on stderr, so
        # scripts can distinguish no-match from match by exit code alone
        if not matches:
            typer.echo('No matches found.', err=True)
            raise SystemExit(1)
        elif lines:
            for relpath, line_number, line_text in matches:
                typer.echo(f'{relpath}:{line_number}: {line_text}')
        elif lineno:
            for relpath, line_number, _line_text in matches:
                typer.echo(f'{relpath}:{line_number}')
        else:
            seen = set()
            for relpath, _line_number, _line_text in matches:
                if relpath not in seen:
                    seen.add(relpath)
                    typer.echo(relpath)

    return app


def update(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``update`` command."""
    # folder name argument
    name_help = 'Restrict scope to named subtree (relative path).'
    name = typer.Argument(None, help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # check flag
    check_help = 'Report files that would change without writing them.'
    check = typer.Option(False, '--check', help=check_help)
    # full flag
    full_help = 'Print every narration line instead of per-category counts.'
    full = typer.Option(False, '--full', help=full_help)
    # count flag
    count_help = (
        'Print one line per narration category: its count, or a lone skip'
        ' (the default).'
    )
    count = typer.Option(False, '--count', help=count_help)

    @command(app, 'update')
    def _update(
        name: Optional[str] = name,
        path: Optional[str] = path,
        check: bool = check,
        full: bool = full,
        count: bool = count,
    ) -> None:
        """Update wiki files.

        Rewrites whatever drifted from the generated form: index links,
        frontmatter fields, and CRLF line endings. Restores a missing
        .wiki/settings.json ({}) and prunes broken links, announcing
        each removal. Narrations condense to one count line per category
        by default, a lone skip keeping its own line, which names the
        file; --full prints every line. Exits 0 after a successful run;
        with --check, writes nothing and exits 1 when changes are
        pending, and a command error exits 2 -- so a gate reading
        --check's 1 as pending drift never reads a failed run as one.
        A missing .wiki/settings.json that git still holds is not
        restored: the command stops and says to restore it from git.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        if full and count:
            raise typer.BadParameter('--full and --count are mutually exclusive.')
        wiki = resolve(path)
        # a writing run writes through no symlink git tracks; a dry run
        # writes nothing
        if not check:
            wiki._check_links(
                named_paths(path, wiki._named_root), writes='cache', listed={}
            )
        # update narrations are a side report (the diff is the record), so
        # they default to condensed; --full restores the per-line narration
        notices: list[Event] = []

        def _capture(event: Event, **kwargs: Any) -> Event:
            """Capture a notice; stream it in --full mode (order preserved)."""
            notices.append(event)
            if full:
                # a dry run words a change as pending, never as done
                line = _notice_line(event, check=check)
                typer.echo(line, err=True)
            return event

        wiki.on_notice = _capture
        # flush the captured notices even when update raises: one-time lines
        # (a restored marker) describe mutations that already happened and
        # must never be swallowed by the error path
        try:
            updated = wiki.update(name=name, check=check)
        finally:
            if not full:
                pointer = 'Run with --full to list each line.'
                for line in _condense(notices, pointer=pointer, check=check):
                    typer.echo(line, err=True)
        file_count = len(updated)
        s = 's' if file_count != 1 else ''
        # dry run: report would-change files and exit nonzero if any
        if check:
            if updated:
                for relpath in updated:
                    typer.echo(f'Would update: {relpath}')
                typer.echo(
                    f'\n{file_count} file{s} would change'
                    f' (run without --check to apply).'
                )
                raise SystemExit(1)
            typer.echo('Nothing to update.')
            return
        if updated:
            typer.echo(f'Updated {file_count} file{s}.')
        else:
            typer.echo('Nothing to update.')

    return app


def new(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = _resolve_refusing_inside,
) -> typer.Typer:
    """Register the ``new`` command."""
    # folder name argument
    name_help = 'Folder to create and index (relative path below the wiki root).'
    name = typer.Argument(..., help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # desc option
    desc_help = 'Authored description for the index frontmatter.'
    desc = typer.Option(..., '--desc', help=desc_help)
    # content option
    content_help = 'Authored content for the section below the *** delimiter.'
    content = typer.Option(..., '--content', help=content_help)

    @command(app, 'new')
    def _new(
        name: str = name,
        path: Optional[str] = path,
        desc: str = desc,
        content: str = content,
    ) -> None:
        """Create an indexed folder with an authored desc and content.

        The generator for deliberate index creation: it refuses to emit
        without both inputs, since descriptions and content are
        authored, never auto-stubbed -- a mechanically generated
        adoption lands lint-complete instead of hiding a hand-fill
        step. Creates the folder when missing (an existing folder of
        raw files is the expected shape; the parent must already be
        indexed), writes its _index.md carrying the desc and content, and
        runs a scoped update on the parent folder so the new row --
        desc included -- wires in the same pass. The sweep covers the
        parent's whole subtree (the entire wiki for a top-level
        folder), so pending maintenance in that scope -- adoptions,
        prunes -- lands in the same run.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        # the inputs land in frontmatter and prose, which every writer encodes
        # as UTF-8: an argv byte no UTF-8 decodes is refused at the boundary
        for option, value in (('NAME', name), ('--desc', desc), ('--content', content)):
            require_utf8(option, value)
        wiki = resolve(path)
        # the run writes through no symlink git tracks
        wiki._check_links(
            named_paths(path, wiki._named_root), writes='cache', listed={}
        )
        # the scoped sweep narrates like update's condensed default
        notices: list[Event] = []

        def _capture(event: Event, **kwargs: Any) -> Event:
            """Capture a notice for the condensed report."""
            notices.append(event)
            return event

        wiki.on_notice = _capture
        try:
            created = wiki.new(name, desc=desc, content=content)
        finally:
            # new takes no --full, and its sweep is done: a dry run of
            # update lists each skip without writing, save a file edited
            # during a run, which only a write meets and whose count line
            # names its own remedy
            pointer = 'Run `wiki update --check --full` to list each line.'
            lines = _condense(
                notices,
                pointer=pointer,
                unlisted=(WriteSkipEvent,),
                check=False,
            )
            for line in lines:
                typer.echo(line, err=True)
        typer.echo(f'Created {created}.')

    return app


def lint(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``lint`` command."""
    # folder name argument
    name_help = 'Restrict scope to named subtree (relative path).'
    name = typer.Argument(None, help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # full flag
    full_help = 'Print every note line instead of one count line per repeated kind.'
    full = typer.Option(False, '--full', help=full_help)
    # count flag
    count_help = 'Print only the closing issue/note summary.'
    count = typer.Option(False, '--count', help=count_help)
    # json flag
    as_json_help = (
        'Emit one JSON document on stdout (typed findings with severities)'
        ' instead of the prose report; the exit-code contract is unchanged.'
    )
    as_json = typer.Option(False, '--json', help=as_json_help)

    @command(app, 'lint')
    def _lint(
        name: Optional[str] = name,
        path: Optional[str] = path,
        full: bool = full,
        count: bool = count,
        as_json: bool = as_json,
    ) -> None:
        """Check wiki health.

        Two severities on two streams: issues print to stdout and gate
        the exit code (1 when any are found, 0 when the wiki is clean,
        2 on a command error -- an unresolvable wiki, a bad subtree, a
        refused hook); notes print to stderr and never affect the exit
        code. Issues are lint's product, so every issue prints by
        default; notes are advisory, so a note kind that repeats
        condenses to one count line (--full lists every note), and
        --count condenses the run to the closing summary. The
        prose report is for humans -- a script must branch on the exit
        code or read --json (one document on stdout carrying every
        finding typed, with an explicit severity and kind), never parse
        the prose streams.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        if full and count:
            raise typer.BadParameter('--full and --count are mutually exclusive.')
        if as_json and (full or count):
            raise typer.BadParameter('--json cannot combine with --full/--count.')
        # count the soft notes lint sends to stderr, so the closing summary
        # reflects them instead of contradicting the notes still on screen
        notices: list[Event] = []

        def _capture(event: Event, **kwargs: Any) -> Event:
            """Capture a notice; stream it in --full mode (order preserved)."""
            notices.append(event)
            if full:
                line = _notice_line(event)
                typer.echo(line, err=True)
            return event

        # every failure here -- an unresolvable wiki or subtree, a refused
        # or broken hook, malformed settings -- is a command error the
        # wrapper exits 2 on, leaving 1 to mean exactly "issues found"
        wiki = resolve(path)
        wiki.on_notice = _capture
        # flush the condensed notes even when lint raises, as --full would
        # have streamed them before the error
        try:
            issues = wiki.lint(name=name)
        finally:
            if not (full or count or as_json):
                for line in _condense_notes(notices):
                    typer.echo(line, err=True)
        # resolver diagnostics ride the report as typed notes too -- the
        # resolution already streamed their prose to stderr, so they join
        # the count and the document, never a second print
        notices[:0] = wiki.resolver_notices
        # --json: the whole report is one machine-readable document on
        # stdout; only the exit code is shared with the prose modes
        if as_json:
            document = _lint_document(issues, notices)
            output = json.dumps(document, ensure_ascii=False, indent=2)
            typer.echo(output)
            if issues:
                raise SystemExit(1)
            return
        note_count = len(notices)
        note_s = 's' if note_count != 1 else ''
        if issues:
            # issues are the product: every line prints unless condensed
            if not count:
                for issue in issues:
                    typer.echo(issue)
            issue_count = len(issues)
            s = 's' if issue_count != 1 else ''
            if note_count:
                summary = f'{issue_count} issue{s}, {note_count} note{note_s}.'
            else:
                summary = f'{issue_count} issue{s} found.'
            if count:
                typer.echo(summary)
            else:
                typer.echo(f'\n{summary}')
            raise SystemExit(1)
        elif note_count:
            typer.echo(f'No issues found ({note_count} note{note_s}).')
        else:
            typer.echo('No issues found.')

    return app


def map(
    app: typer.Typer,
    *,
    resolve: Callable[[Optional[str]], Wiki] = resolve_wiki,
) -> typer.Typer:
    """Register the ``map`` command."""
    # folder name argument
    name_help = 'Restrict scope to named subtree (relative path).'
    name = typer.Argument(None, help=name_help)
    # wiki root option
    path_help = (
        'Wiki root directory. Defaults to the enclosing wiki root (the'
        ' ancestor declaring .wiki/settings.json, else the outermost'
        ' _index.md chain), else {cwd}/wiki/.'
    )
    path = typer.Option(None, '--path', help=path_help)
    # maximum depth option
    depth_help = 'Maximum tree depth (0 means top-level only).'
    depth = typer.Option(
        None,
        '--depth',
        help=depth_help,
        parser=parse_int,
        metavar='INTEGER',
    )
    # description flag
    desc_help = 'Show descriptions from parent index.'
    desc = typer.Option(True, '--desc/--no-desc', help=desc_help)
    # description character limit option
    desc_limit_help = (
        'Max characters per description (defaults to the map.desc_limit'
        ' setting, else untruncated); -1 disables truncation.'
    )
    desc_limit = typer.Option(
        None,
        '--desc-limit',
        help=desc_limit_help,
        parser=parse_int,
        metavar='INTEGER',
    )
    # category filter option
    category_help = 'Comma-separated categories (empty string for uncategorized only).'
    category = typer.Option(None, '--category', help=category_help)
    # markdown flag
    markdown_help = 'Show only markdown or non-markdown entries (folders always shown).'
    markdown = typer.Option(None, '--markdown/--no-markdown', help=markdown_help)
    # words flag
    words_help = (
        'Show word counts -- "(page)" for a page, "(page/tree)" for a folder'
        ' (its index and its whole subtree), k/m-abbreviated past a thousand;'
        ' cached under .wiki/cache/.'
    )
    words = typer.Option(True, '--words/--no-words', help=words_help)
    # stat flag
    stat_help = (
        'Print a one-line size summary of the rendered tree (lines, chars,'
        ' words) instead of the tree itself.'
    )
    stat = typer.Option(False, '--stat', help=stat_help)

    @command(app, 'map')
    def _map(
        name: Optional[str] = name,
        path: Optional[str] = path,
        depth: Optional[int] = depth,
        desc: bool = desc,
        desc_limit: Optional[int] = desc_limit,
        category: Optional[str] = category,
        markdown: Optional[bool] = markdown,
        words: bool = words,
        stat: bool = stat,
    ) -> None:
        """Print a compact tree overview of the wiki.

        --stat sizes the dump instead of printing it -- the cheap probe
        before dumping a large wiki.
        """
        # an empty --path is a usage error, never the default root
        refuse_empty_path(path)
        # validate numeric bounds
        if (depth is not None) and (depth < 0):
            raise typer.BadParameter('--depth must be >= 0.')
        if (desc_limit is not None) and (desc_limit < -1):
            raise typer.BadParameter('--desc-limit must be >= -1.')
        # parse category filter
        category_filter = None
        if category is not None:
            category_filter = [c for c in category.split(',') if c]
        # stream map's notices (the markerless-index warning) to stderr
        wiki = resolve(path)
        # a run that counts words writes the counts cache through no symlink
        # git tracks; one that counts none writes nothing
        if words:
            wiki._check_links(
                named_paths(path, wiki._named_root), writes='cache', listed={}
            )
        wiki.on_notice = _echo_notice
        result = wiki.map(
            name=name,
            depth=depth,
            desc=desc,
            desc_limit=desc_limit,
            category=category_filter,
            markdown=markdown,
            words=words,
        )
        # --stat: report the size of the tree the same flags would print
        if stat:
            line_count = len(result.splitlines())
            char_count = len(result)
            word_count = len(result.split())
            line_s = 's' if line_count != 1 else ''
            char_s = 's' if char_count != 1 else ''
            word_s = 's' if word_count != 1 else ''
            summary = (
                f'{line_count} line{line_s}, {char_count} char{char_s},'
                f' {word_count} word{word_s}'
            )
            typer.echo(summary)
            return
        if result:
            typer.echo(result)
            return
        # an empty map of a markerless index is not an empty wiki: map already
        # warned about the missing *** marker, so don't also claim emptiness
        folder = wiki._resolve_folder(name) if name else wiki._root
        if not wiki._index_missing_marker(folder):
            # a scope or a filter narrowed the run: nothing shown is no sign
            # that the wiki holds nothing
            if name or (category is not None) or (markdown is not None):
                typer.echo('No entries match.')
            else:
                typer.echo('Wiki is empty.')

    return app


def merge(app: typer.Typer) -> typer.Typer:
    """Register the ``_merge`` command."""
    # base argument
    base_help = 'Common ancestor version (%O).'
    base = typer.Argument(..., help=base_help)
    # ours argument
    ours_help = 'Current branch version (%A); receives the merged result.'
    ours = typer.Argument(..., help=ours_help)
    # theirs argument
    theirs_help = 'Other branch version (%B).'
    theirs = typer.Argument(..., help=theirs_help)
    # marker size argument
    marker_size_help = 'Conflict-marker size (%L).'
    marker_size = typer.Argument(..., help=marker_size_help)
    # pathname argument
    pathname_help = 'Repo-relative pathname of the merging file (%P).'
    pathname = typer.Argument(..., help=pathname_help)

    # a %P pathname may lead with a dash; never parse it as an option
    context_settings = {'ignore_unknown_options': True}

    # NOTE: no help option -- a pathname such as -h.md read as a help flag
    #   would exit 0 with nothing merged, which git takes for a clean merge
    @command(app, '_merge', context_settings=context_settings, add_help_option=False)
    def _merge(
        base: str = base,
        ours: str = ours,
        theirs: str = theirs,
        marker_size: str = marker_size,
        pathname: str = pathname,
    ) -> None:
        """Run the wiki merge driver (invoked by git).

        init/config register a merge.wiki driver that runs ``wiki _merge %O
        %A %B %L %P`` -- a stable entry point that survives the venv rebuilds
        and moves an absolute script path silently breaks on -- and falls back
        to git's own text merge when the CLI is not on PATH. The real pathname
        (%P) dispatches internally, so the registration string never changes:
        an ``_index.md`` below a declared wiki root gets the field-aware
        index merge, a page the wiki manages a text merge over settled
        stamps, and everything else a plain text merge. Both wiki merges keep
        the later ``updated`` stamp, and a clean index merge gets the H1 and
        row order ``wiki update`` writes. Text conflicts are labeled ours,
        base and theirs. A NUL byte in any input leaves ours untouched
        and reports a conflict.
        """
        # settlement can replace the very line that holds a NUL byte
        for side in (ours, base, theirs):
            _check_merge_side(pathlib.Path(side))
        # dispatch on the real pathname: an _index.md below a declared wiki
        # root -> field-aware index merge (git runs merge drivers at the
        # worktree toplevel, so the repo-relative %P resolves from the cwd)
        folder = pathlib.Path(pathname).parent
        root = None
        for ancestor in (folder, *folder.parents):
            if (ancestor / WIKI_SETTINGS).is_file():
                # joined to the cwd, a root in a folder named ~ is never read
                # as the home folder
                root = ancestor.absolute()
                break
        index = pathlib.PurePosixPath(pathname).name == WIKI_INDEX
        if index and (root is not None):
            package = pathlib.Path(__file__).parent.parent.parent
            script = package / '_assets' / 'git' / 'merge_index.sh'
            cmd = ['bash', f'{script}', ours, base, theirs, marker_size]
            # judge ours' index before the script writes the merge over it
            wiki = _index_canonicalizer(root, pathlib.Path(ours))
            # restamp ours first: the script resolves the stamps to ours'
            _merge_stamps(
                root=root,
                base=pathlib.Path(base),
                ours=pathlib.Path(ours),
                theirs=pathlib.Path(theirs),
            )
        # a page the wiki manages: settle both sides' stamps first, so a
        # merge whose sides differ in them alone comes out clean, then the
        # text merge, labeled as the index merge labels its conflicts
        elif (root is not None) and _is_managed_page(
            root,
            pathlib.Path(pathname).absolute(),
        ):
            _merge_stamps(
                root=root,
                base=pathlib.Path(base),
                ours=pathlib.Path(ours),
                theirs=pathlib.Path(theirs),
            )
            size = f'--marker-size={marker_size}'
            labels = ['-L', 'ours', '-L', 'base', '-L', 'theirs']
            cmd = [
                'git',
                *_GIT_OPTIONS,
                'merge-file',
                size,
                *labels,
                ours,
                base,
                theirs,
            ]
            wiki = None
        # any other file class: a three-way text merge, labeled the same way
        # -- an _index.md outside every declared wiki (a site generator's
        # content page) is not tool-owned, and the index merge would resolve
        # its pre-*** region to ours, silently dropping theirs' edits
        else:
            size = f'--marker-size={marker_size}'
            labels = ['-L', 'ours', '-L', 'base', '-L', 'theirs']
            cmd = [
                'git',
                *_GIT_OPTIONS,
                'merge-file',
                size,
                *labels,
                ours,
                base,
                theirs,
            ]
            wiki = None
        # Git only stops the merge for a driver exit above 128, even
        # when the merge program could not start.
        try:
            result = subprocess.run(cmd)
        except OSError as e:
            line = f'{type(e).__name__}: {e}'
            typer.echo(line, err=True)
            raise SystemExit(255) from None
        # git merge-file counts conflicts up to 127. Exit 128 is a failure.
        if result.returncode == 128:
            raise SystemExit(255)
        # bring a clean index merge's H1 and row order to update's form --
        # the script keeps ours' H1 and appends each row only theirs carries
        # below ours' (a conflicted merge is resolved by hand, then updated)
        if (wiki is not None) and (result.returncode == 0):
            _canonicalize_index(wiki, pathlib.Path(ours))
        raise SystemExit(result.returncode)

    return app


# ------ helper functions


def _lint_document(issues: list[Issue], notices: list[Event]) -> dict:
    """Build the ``lint --json`` document from issues and captured notes.

    Every finding carries an explicit ``severity`` -- ``issue`` gates the
    exit code, ``note`` never does -- and its machine ``kind`` with the
    per-kind payload fields beside the rendered ``text``, so a scripted
    consumer branches on typed fields instead of parsing prose or
    re-deriving the split from output streams. Issues read their
    ``kind``/``fields`` off the :class:`~wiki.core.wiki.Issue` rows lint
    returns; notes read theirs off the event class (snake-cased) and its
    annotations.

    Args:
        issues: Issues from ``Wiki.lint``, in report order.
        notices: Captured note events, in emission order.

    Returns:
        The document as a JSON-ready dict: ``issues``, ``notes``, and a
        ``summary`` with both counts.

    """
    issue_rows = []
    for issue in issues:
        row: dict[str, Any] = {'severity': 'issue', 'kind': issue.kind}
        row.update(issue.fields)
        row['text'] = str(issue)
        issue_rows.append(row)
    notes = []
    for event in notices:
        row: dict[str, Any] = {
            'severity': 'note',
            'kind': event.name.removesuffix('_EVENT').lower(),
        }
        # payload fields are the event's class annotations; an unset
        # optional field (and the funnel severity) stays out of the row
        for field in typing.get_type_hints(type(event)):
            if field == 'logging_level':
                continue
            value = getattr(event, field, None)
            if value is not None:
                row[field] = value
        row['text'] = event.description
        notes.append(row)
    return {
        'issues': issue_rows,
        'notes': notes,
        'summary': {'issues': len(issue_rows), 'notes': len(notes)},
    }


def _condense(
    notices: list[Event],
    *,
    pointer: str,
    unlisted: tuple[type[Event], ...] = (),
    check: bool,
) -> list[str]:
    """Collapse captured update events to one line per category.

    Each change category (see ``_UPDATE_CATEGORIES``) aggregates into a
    single count line standing at its first occurrence, worded for an
    apply or ``--check`` run. A kind that changes no file (see
    ``_UPDATE_NOTE_CATEGORIES``) aggregates the same way from two
    notices up, and a closing ``pointer`` line then says how to list
    them; its lone notice, and every event with no row (one-time restore
    lines), keeps its own line in place.

    Args:
        notices: Captured update events, in emission order.
        pointer: The line that says how to list what a count line of
            ``_UPDATE_NOTE_CATEGORIES`` stands for.
        unlisted: The kinds of ``_UPDATE_NOTE_CATEGORIES`` the pointer's
            command never lists; a count line of one draws no pointer.
        check: Whether the run is a ``--check`` dry run.

    Returns:
        Condensed narration lines, in first-occurrence order.

    """
    changes = {event_class: row for event_class, *row in _UPDATE_CATEGORIES}
    notes = dict(_UPDATE_NOTE_CATEGORIES)
    # tally each category, remembering its first event and where it appeared
    counts: dict[type[Event], int] = {}
    first_seen: dict[type[Event], tuple[int, Event]] = {}
    lines: list[tuple[int, str]] = []
    for position, event in enumerate(notices):
        event_class = type(event)
        if (event_class in changes) or (event_class in notes):
            counts[event_class] = counts.get(event_class, 0) + 1
            first_seen.setdefault(event_class, (position, event))
        else:
            lines.append((position, _notice_line(event)))
    # render one line per category at its first-seen position: a change
    # category is always a count line, a lone note keeps its own
    for event_class, (position, event) in first_seen.items():
        n = counts[event_class]
        if event_class in changes:
            one, many, check_one, check_many, _line = changes[event_class]
            if check:
                one, many = check_one, check_many
            line = one if n == 1 else many.format(n=n)
        elif n == 1:
            line = _notice_line(event)
        else:
            line = notes[event_class].format(n=n)
        lines.append((position, line))
    # say how to list what the note count lines stand for
    listed = [event_class for event_class in notes if event_class not in unlisted]
    if any(counts.get(event_class, 0) > 1 for event_class in listed):
        lines.append((len(notices), pointer))
    return [line for _position, line in sorted(lines)]


def _notice_line(event: Event, *, check: bool = False) -> str:
    """Quote unsafe names on stderr without changing the event or lint --json."""
    # The event descriptions already quote patterns and folder settings.
    names = {}
    for field in ('path', 'target', 'label', 'page', 'source', 'canonical'):
        value = vars(event).get(field)
        if isinstance(value, str):
            shown = diagnostic(value)
            if shown != value:
                names[field] = shown
    # an overwrite built without its page names the target plus the
    # .md it strips, as its description does
    if isinstance(event, DescOverwriteEvent) and not event.page:
        names['page'] = diagnostic(f'{event.target}.md')
    if names:
        event = copy.copy(event)
        vars(event).update(names)
    return _check_line(event) if check else event.description


def _check_line(event: Event) -> str:
    """Return an update event's line as a ``--check --full`` run words it.

    A change reads as pending (``Would adopt bare page: ...``), from its
    category's ``check_line`` in ``_UPDATE_CATEGORIES``, where the
    event's description reads as done. Every other event reports a skip
    or a state, true of a dry run as written, and keeps its description.

    Args:
        event: The update event to word.

    Returns:
        The event's dry-run narration line.

    """
    for event_class, *_counts, check_line in _UPDATE_CATEGORIES:
        if type(event) is event_class:
            result = check_line.format(**vars(event))
            # an adoption says when the page's H1 would seed its title, as
            # the applied line does
            if isinstance(event, PageAdoptEvent) and event.title:
                result += ' (would seed title: from its H1)'
            return result
    return event.description


def _condense_notes(notices: list[Event]) -> list[str]:
    """Collapse captured lint notes to one count line per repeated kind.

    Each kind in ``_LINT_NOTE_CATEGORIES`` with two or more notes
    aggregates into a single count line standing at its first
    occurrence, and a closing line names ``--full`` for the detail; a
    kind's lone note, and every note of a kind with no row, keeps its
    own line in place.

    Args:
        notices: Captured lint notes, in emission order.

    Returns:
        Condensed note lines, in first-occurrence order.

    """
    # tally each category, remembering its first note and where it appeared
    counts: dict[int, int] = {}
    first_seen: dict[int, tuple[int, Event]] = {}
    lines: list[tuple[int, str]] = []
    for position, event in enumerate(notices):
        for index, (event_class, _many) in enumerate(_LINT_NOTE_CATEGORIES):
            if type(event) is event_class:
                counts[index] = counts.get(index, 0) + 1
                first_seen.setdefault(index, (position, event))
                break
        else:
            lines.append((position, _notice_line(event)))
    # a lone note keeps its line; a repeated kind becomes one count line
    for index, (position, event) in first_seen.items():
        _event_class, many = _LINT_NOTE_CATEGORIES[index]
        n = counts[index]
        line = _notice_line(event) if n == 1 else many.format(n=n)
        lines.append((position, line))
    # name the flag that lists what the count lines stand for
    if any(n > 1 for n in counts.values()):
        lines.append((len(notices), 'Run with --full to list each note.'))
    return [line for _position, line in sorted(lines)]


def _echo_notice(event: Event, **kwargs: Any) -> Event:
    """Stream a notice event to stderr.

    The ``on_notice`` sink for commands with no capture or condensed
    mode (init, config, map, match, search), so notices print as they fire.

    Args:
        event: The notice event to stream.
        **kwargs: Extra hook arguments (unused).

    Returns:
        The event, unchanged.

    """
    line = _notice_line(event)
    typer.echo(line, err=True)
    return event


def _echo_unapplied_settings(root: pathlib.Path, settings: Optional[dict]) -> None:
    """Say on stderr when ``init --settings`` is not what the wiki at ``root`` holds.

    ``init`` never changes the settings of an existing wiki, and it exits
    0 there, so the line is the caller's one sign that the policy it
    passed is not in force. The two compare as JSON text with sorted
    keys, so key order and spacing never matter, and a settings file that
    is missing or cannot be read holds something else.

    Args:
        root: Wiki root the command ran on.
        settings: The parsed ``--settings`` object, or ``None`` without one.

    """
    if settings is None:
        return
    # the engine reads a missing file as all defaults, as it reads an empty
    # object, so only a file that stands is compared
    held = None
    if (root / WIKI_SETTINGS).is_file():
        try:
            held = json.dumps(Wiki(root)._settings, sort_keys=True)
        # a file that cannot be read holds something else
        except ValueError:
            held = None
    if held != json.dumps(settings, sort_keys=True):
        line = (
            '--settings was not applied: init leaves the settings of the wiki at'
            f' {diagnostic(root)} as they are.'
        )
        typer.echo(line, err=True)


def _check_merge_side(path: pathlib.Path) -> None:
    """Report a binary side as a conflict, a read failure as a failed driver.

    Git's text merge exits 255 on both. Git reads a driver's exit above
    128 as a failure and stops the whole merge.

    Args:
        path: One of the three files git hands the driver.

    """
    try:
        data = wiki.util.fs.read_regular(path)
    except OSError as e:
        typer.echo(f'error: {e}', err=True)
        raise SystemExit(255) from None
    if b'\0' in data:
        line = f'error: Cannot merge binary files: {diagnostic(path)}'
        typer.echo(line, err=True)
        raise SystemExit(1)


def _index_canonicalizer(root: pathlib.Path, path: pathlib.Path) -> Optional[Wiki]:
    """Return the engine to canonicalize a merged ``_index.md`` with, if any.

    The engine is the wiki's own class (a ``.wiki/wiki.py`` hook may order
    rows its own way), and it serves only when it leaves the current
    branch's index as written: an index another class wrote -- a
    subclass's update with its own category order -- stays as merged, since
    this class would make it stale.

    Args:
        root: Wiki root the index sits under.
        path: The current branch's index (%A), read before the merge.

    Returns:
        The engine, or ``None`` to leave the merged index as it is.

    """
    # NOTE: a merge driver passes the merge's exit code through untouched,
    #   and the index merge stands without this step, so any failure here --
    #   a hook that will not load, construct or run, bytes that are not
    #   UTF-8 -- leaves the index as merged rather than failing a clean merge
    try:
        text = path.read_bytes().decode('utf-8')
    except (OSError, UnicodeDecodeError):
        return None
    # the wiki's class may be hook code, loaded from outside the package,
    # which can raise anything -- an exit included, which would end the
    # driver before the merge runs
    try:
        wiki = load_wiki_class(root)(root)
        if wiki.canonicalize_index(text) != text:
            return None
    except (Exception, SystemExit):
        return None
    return wiki


def _merge_stamps(
    root: pathlib.Path,
    base: pathlib.Path,
    ours: pathlib.Path,
    theirs: pathlib.Path,
) -> None:
    """Restamp both sides of a wiki file's merge with the stamps it keeps.

    The wiki's own class settles the stamps
    (:meth:`~wiki.core.wiki.Wiki._settle_stamps`): ``updated`` the later of
    the two sides', and ``created``, over a base without one, the earlier.
    Each side the settlement changes is rewritten in place before the
    merge runs.

    Args:
        root: Wiki root the file sits under.
        base: The common ancestor's copy (%O).
        ours: The current branch's copy (%A), restamped in place.
        theirs: The other branch's copy (%B), restamped in place.

    """
    # NOTE: a merge driver passes the merge's exit code through untouched,
    #   and the merge stands without this step, so any failure here -- a
    #   hook that will not load or construct, bytes that are not UTF-8, a
    #   write that fails -- leaves the sides as they are, and the merge
    #   resolves the stamps itself
    try:
        base_text, ours_text, theirs_text = (
            path.read_bytes().decode('utf-8') for path in (base, ours, theirs)
        )
    except (OSError, UnicodeDecodeError):
        return
    # the wiki's class may be hook code, loaded from outside the package,
    # which can raise anything -- an exit included, which would end the
    # driver before the merge runs
    try:
        engine = load_wiki_class(root)(root)
        ours_settled, theirs_settled = engine._settle_stamps(
            base_text,
            ours_text,
            theirs_text,
        )
    except (Exception, SystemExit):
        return
    # write each side its settled text changed
    sides = [
        (ours, ours_text, ours_settled),
        (theirs, theirs_text, theirs_settled),
    ]
    for path, text, settled in sides:
        if settled == text:
            continue
        try:
            wiki.util.fs.write_atomic(path, settled)
        except OSError:
            return


def _is_managed_page(root: pathlib.Path, path: pathlib.Path) -> bool:
    """Return ``True`` if the wiki at ``root`` manages the page at ``path``.

    The wiki's own class judges it (:meth:`~wiki.core.wiki.Wiki._manages_page`):
    a Markdown page its walk would index, not one excluded, gitignored, or
    under a dot folder.

    Args:
        root: Wiki root the page sits under.
        path: The page's pathname (%P), joined to the cwd as ``root`` is.

    Returns:
        Whether the page takes the merge over settled stamps.

    """
    # NOTE: a merge driver passes the merge's exit code through untouched,
    #   and git's default text merge stands without this step, so any
    #   failure here -- hook code from outside the package that will not
    #   load or construct, or exits -- reads the page as unmanaged
    try:
        engine = load_wiki_class(root)(root)
        return engine._manages_page(engine._root / path.relative_to(root))
    except (Exception, SystemExit):
        return False


def _canonicalize_index(engine: Wiki, path: pathlib.Path) -> None:
    """Bring a merged ``_index.md``'s H1 and row order to ``wiki update``'s form.

    The text is written back verbatim, so the lines it leaves alone keep
    their endings, and atomically: the file is replaced whole or, when
    the write fails, left as merged.

    Args:
        engine: The engine :func:`_index_canonicalizer` returned.
        path: The merged index git hands the driver (%A).

    """
    # NOTE: a merge driver passes the merge's exit code through untouched,
    #   and the merge stands without this step, so a failure to read,
    #   canonicalize or write leaves the index as merged
    try:
        text = path.read_bytes().decode('utf-8')
    except (OSError, UnicodeDecodeError):
        return
    # the engine may run hook code, loaded from outside the package, which
    # can raise anything -- an exit included, which would replace the
    # merge's exit code with its own
    try:
        canonical = engine.canonicalize_index(text)
    except (Exception, SystemExit):
        return
    if canonical != text:
        try:
            wiki.util.fs.write_atomic(path, canonical)
        except OSError:
            return
