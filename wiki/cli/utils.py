"""Shared helpers for ``wiki`` CLI commands."""

from __future__ import annotations

import contextlib
import dataclasses
import datetime as dt
import errno
import fcntl
import functools
import importlib.util
import json
import os
import pathlib
import re
import signal
import stat
import sys
import threading
import time
import warnings
from collections.abc import Callable, Iterable, Iterator, Sequence
from types import FrameType
from typing import Any, Literal, Optional, TextIO

import typer

import wiki.core.wiki
import wiki.exceptions
import wiki.util
from wiki.constants import (
    DEFAULT_WIKI_NAME,
    WIKI_CONFIG_DIR,
    WIKI_DIR,
    WIKI_FREEZE_TIME,
    WIKI_INDEX,
    WIKI_SETTINGS,
)
from wiki.core.event import Event
from wiki.core.wiki import Wiki
from wiki.exceptions import _NotRegularFileError, _SymlinkError, _Terminated
from wiki.util.git import GitInputs
from wiki.util.str import diagnostic

__all__ = [
    'command',
    'guard_stderr',
    'guard_stop_signals',
    'parse_int',
    'parse_slice',
    'parse_settings',
    'require_utf8',
    'refuse_empty_path',
    'pattern_hints',
    'is_trusted',
    'trust_root',
    'load_wiki_class',
    'resolve_wiki',
    'resolve_wiki_root',
    'enclosing_wiki_root',
    'refuse_nested_init',
    'named_paths',
    'skill_targets',
    'refuse_irregular_git_inputs',
    'configure_git_merge_driver',
    'read_merge_wiring',
    'write_merge_wiring',
]

# bounds the wait for the trust-store lock in trust_root; long enough to
# outlast many processes trusting at once, short enough that one wedged
# holder refuses in plain language instead of hanging every caller forever
_LOCK_TIMEOUT = 10.0

# how often the bounded wait retries the non-blocking lock acquisition
_LOCK_POLL = 0.05

# the registered merge driver: the wiki's merge when its CLI is on PATH, else
# git's own text merge, labeled as the driver labels its conflicts -- a driver
# command that cannot run leaves a conflict holding ours alone, no markers
_MERGE_DRIVER = (
    'if command -v wiki >/dev/null 2>&1; then wiki _merge %O %A %B %L %P;'
    ' else git merge-file -L ours -L base -L theirs --marker-size=%L %A %O %B; fi'
)

# the line a command opens stderr with while WIKI_FREEZE_TIME fixes the
# clock, so the test seam is never silent in a shell it leaked into
_PINNED_CLOCK_NOTICE = (
    f'{WIKI_FREEZE_TIME} is set: timestamps use its fixed instant, not the clock.'
)

# the .gitattributes blocks mapping files to the merge driver, each a comment
# and its mapping line: index files at the repository root, and every page in
# the wiki root's own file (a caller may match these bytes, so a change here
# is a breaking change)
_INDEX_ATTRIBUTES = ('# Wiki index merge driver', '**/_index.md merge=wiki')
_PAGE_ATTRIBUTES = ('# Wiki page merge driver', '*.md merge=wiki')

# the signals that end a run as SIGTERM does: a terminal that closes (SIGHUP)
# and Ctrl-\ (SIGQUIT) beside it, each unwound as SIGINT unwinds a run
_STOP_SIGNALS = (signal.SIGTERM, signal.SIGHUP, signal.SIGQUIT)

# the one form a number argument takes: an optional sign, then ASCII digits,
# with the leading zeros grouped apart from the digits that carry the value
_INTEGER = re.compile(r'([+-]?)0*([0-9]+)')

# the range a number argument must fit: a signed 64-bit integer, whose
# largest magnitude has 19 digits
_INT64_MIN = -(2**63)
_INT64_MAX = 2**63 - 1
_INT64_DIGITS = 19

# the constructs Python's regex parser warns about, in the order their lines
# print: the words that mark the warning, and the line printed in its place
_PATTERN_HINTS = (
    (
        'nested set',
        "An unescaped '[[' opens a character class; match a wikilink with '\\[\\['.",
    ),
    (
        'Possible set ',
        "A doubled '--', '&&', '~~' or '||' inside a character class is not a set"
        ' operation; escape each character to match it as written.',
    ),
)


def command(
    app: typer.Typer,
    name: str,
    **kwargs: Any,
) -> Callable:
    """Register a CLI command on ``app`` with error wrapping.

    A command error prints ``Error: <message>`` on stderr and exits 2,
    beside typer's own usage errors, so exit 1 is left to mean exactly
    the command's own nonzero outcome and a script gating on one can
    never read a failed run as the other. A write to stdout that fails
    in the command is a command error too, apart from a reader closing
    the pipe, which ends the run with 0. A reader closing stderr's pipe
    never stops a command: under :func:`guard_stderr`, the command runs
    to its end without stderr, and a public command's run then exits 0,
    as after a closed stdout. A command run under a set
    ``WIKI_FREEZE_TIME`` opens stderr with one fixed line; an invalid
    value is a command error, raised before the command does anything.
    A private command never reads the variable.
    """

    def decorator(f: Callable, /) -> Callable:
        if private := name.startswith('_'):
            kwargs.setdefault('hidden', True)

        @functools.wraps(f)
        def wrapper(*args: Any, **kwargs: Any) -> Any:
            try:
                with _run_past_closed_stderr(private=private):
                    # NOTE: a private command's exit code is its caller's
                    #   protocol (git reads the merge driver's as the merge
                    #   outcome), so a WIKI_FREEZE_TIME the command never
                    #   reads must not fail it
                    if (not private) and (wiki.core.wiki._pinned_now() is not None):
                        typer.echo(_PINNED_CLOCK_NOTICE, err=True)
                    return f(*args, **kwargs)
            except (typer.Exit, typer.Abort, typer.BadParameter):
                raise
            except KeyboardInterrupt:
                typer.echo('Interrupted.', err=True)
                raise
            except BrokenPipeError:
                # a downstream reader closed the pipe (not an error):
                # point stdout at devnull so the interpreter's exit
                # flush stays quiet, and end the pipeline successfully
                _point_at_null_device(sys.stdout)
                raise SystemExit(0) from None
            except Exception as e:
                # a stdout that cannot take what it holds (a full device, a
                # descriptor not open for writing, a full non-blocking pipe)
                # fails again at the interpreter's exit flush, which reports
                # it after the error line and exits 120: point it at devnull;
                # a stdout closed at startup is None and one the command
                # closed is closed, both with nothing to flush
                if (sys.stdout is not None) and (not sys.stdout.closed):
                    try:
                        sys.stdout.flush()
                    except OSError:
                        _point_at_null_device(sys.stdout)
                error = type(e).__name__ if private else 'Error'
                typer.echo(f'{error}: {e}', err=True)
                raise SystemExit(2) from None

        return app.command(name, **kwargs)(wrapper)

    return decorator


def guard_stderr() -> None:
    """Point ``sys.stderr`` at a stream that a lost reader never stops.

    A descriptor closed at startup takes the null device, where click
    would print a usage error on stdout. A write to a descriptor not open
    for writing is dropped, as one to a closed descriptor is. A write that
    meets a pipe whose reader has gone is dropped too, and raises
    ``BrokenPipeError``, as the pipe would, except in a command's body,
    which runs on to its end (see :func:`command`). Either way the stream
    turns to the null device, so neither its later writes nor the
    interpreter's flush at exit fail on the same bytes again.
    """
    stream = sys.stderr
    if stream is None:
        # the lowest free descriptor: 2 itself, unless stdin or stdout was
        # closed too, so no file the run opens later takes stderr's place;
        # held open for the whole run, as stderr is
        stream = open(os.devnull, 'w', encoding='utf-8')  # noqa: SIM115
    sys.stderr = _Stderr(stream)


@contextlib.contextmanager
def guard_stop_signals() -> Iterator[None]:
    """Unwind the run on SIGTERM, SIGHUP or SIGQUIT, as Python unwinds it on SIGINT.

    Inside the block, each of these signals raises an exception the
    command does not catch, so a write in progress removes its temp file
    on the way out; once the run has unwound, the process ends by the
    signal, as an unhandled one ends it, whatever the unwind raised in
    the exception's place. A second such signal of one kind ends the
    process at once, and so does one after the block. A signal the
    process inherited as ignored, as ``nohup`` starts a command with
    SIGHUP, or with a handler stays as it was, and off the main thread,
    where Python sets no signal handler, the block runs unguarded.
    """
    # Python sets no signal handler off the main thread
    if threading.current_thread() is not threading.main_thread():
        yield
        return
    # a handler or an ignore the process inherited stays in force
    guarded = [
        signum for signum in _STOP_SIGNALS if signal.getsignal(signum) == signal.SIG_DFL
    ]
    received: list[int] = []

    def terminate(signum: int, frame: Optional[FrameType]) -> None:
        """Unwind the run on the first stop signal, and leave the next to end it."""
        received.append(signum)
        signal.signal(signum, signal.SIG_DFL)
        raise _Terminated

    for signum in guarded:
        signal.signal(signum, terminate)
    try:
        yield
    finally:
        # NOTE: the unwind can raise in the exception's place (a held note
        #   printed to a terminal that hung up fails with EIO), so the record,
        #   not the exception, ends the process; the handler restored the
        #   default action, so this ends it
        if received:
            signal.raise_signal(received[-1])
        for signum in guarded:
            signal.signal(signum, signal.SIG_DFL)


def parse_int(value: str) -> int:
    """Parse a number argument: an optional sign and ASCII digits.

    The number must fit a signed 64-bit integer. ``int`` reads more than
    this form (surrounding whitespace, ``_`` between digits, the digits
    of any script), so the form is checked before ``int`` sees the value.
    """
    message = f'{value!r} is not a valid integer.'
    match = _INTEGER.fullmatch(value)
    # a run past the digit count is out of range whatever it holds, and
    # int() raises on one of several thousand digits
    if (match is None) or (len(match[2]) > _INT64_DIGITS):
        raise typer.BadParameter(message)
    result = int(match[1] + match[2])
    if not (_INT64_MIN <= result <= _INT64_MAX):
        raise typer.BadParameter(message)
    return result


def parse_slice(value: Optional[str]) -> tuple[Optional[int], Optional[int]]:
    """Parse a slice string into ``(start, stop)``."""
    if value is None:
        return None, None
    message = f'Invalid slice format: {value!r} (expected n:m, n:, or :m).'
    if ':' not in value:
        raise typer.BadParameter(message)
    left, right = value.split(':', 1)
    try:
        start = parse_int(left) if left else None
        stop = parse_int(right) if right else None
    except typer.BadParameter as e:
        raise typer.BadParameter(message) from e
    return start, stop


def parse_settings(value: Optional[str]) -> Optional[dict]:
    """Parse a ``--settings`` JSON object string.

    The text is held to what a settings file is held to (see
    :func:`wiki.util.json.strict_loads`), so a seed that parses is never
    written as a file the next command refuses.
    """
    if value is None:
        return None
    try:
        result = wiki.util.json.strict_loads(value)
    except ValueError as e:
        raise typer.BadParameter(f'--settings must be valid JSON ({e}).') from e
    if not isinstance(result, dict):
        raise typer.BadParameter('--settings must be a JSON object.')
    return result


def require_utf8(option: str, value: str) -> None:
    """Refuse an argument holding a byte no UTF-8 decodes.

    The shell hands such a byte over as a lone surrogate, which every
    writer's UTF-8 encoding rejects; refusing at the boundary keeps it
    out of a frontmatter block that would then fail every later run.
    """
    try:
        value.encode('utf-8')
    except UnicodeEncodeError:
        raise typer.BadParameter(f'{option} is not valid UTF-8.') from None


def refuse_empty_path(path: Optional[str]) -> None:
    """Refuse an empty ``--path`` value.

    Read as no ``--path`` at all, an empty value would send a script with
    an unset variable (``--path "$WIKI"``) to whichever wiki the current
    folder resolves to, where the command would run and exit 0.
    """
    if path == '':
        raise typer.BadParameter('--path must not be empty.')


def pattern_hints(pattern: str) -> list[str]:
    """Return one line for each risky construct in a regex ``pattern``.

    The lines stand in for the warnings Python's parser raises: one for an
    unescaped ``[[``, then one for a doubled set operator inside a
    character class. A pattern that does not compile keeps the lines its
    parse reached.
    """
    # the cache answers a pattern it has compiled without parsing it, and
    # only the parser warns
    re.purge()
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter('always', FutureWarning)
        # refusing a pattern that does not compile is the engine's job
        try:
            re.compile(pattern)
        except (re.error, OverflowError, RecursionError):
            pass
    messages = [
        str(warning.message)
        for warning in caught
        if issubclass(warning.category, FutureWarning)
    ]
    return [
        hint
        for marker, hint in _PATTERN_HINTS
        if any(marker in message for message in messages)
    ]


def is_trusted(root: pathlib.Path, /) -> bool:
    """Return whether ``root`` is on the user's trusted-wiki list."""
    # a hand-edited non-dict 'trusted' value reads as an empty store -- a
    # string would turn `in` into substring matching and over-trust prefixes
    trusted = _read_global_settings().get('trusted')
    return isinstance(trusted, dict) and str(root.expanduser().resolve()) in trusted


def trust_root(root: pathlib.Path) -> pathlib.Path:
    """Record ``root`` as trusted in the user-global settings; return the key.

    The store is ``~/.wiki/settings.json`` (``0600`` under a ``0700``
    home), a ``{trusted: {resolved_path: timestamp}}`` map keyed by the
    resolved root. Absolute paths are correct here -- this is a
    machine-local store, not repo-committed data.
    """
    resolved = root.expanduser().resolve()
    home = _config_home()
    # create only what is missing: mkdir(exist_ok=True) reports a symlinked
    # home pointing at a non-directory (a dotfiles target not yet
    # materialized, a link into an unmounted volume) as a bare
    # FileExistsError, which names neither WIKI_CONFIG_DIR nor the fix --
    # leave any existing name for the guarded open below to judge
    if not home.is_symlink():
        home.mkdir(parents=True, exist_ok=True)
    # tighten the home through its guarded descriptor, like the store file:
    # a plain chmod follows a pre-planted symlink and re-modes a directory
    # outside the store's custody -- with the store then written inside it
    home_fd = _open_config_home()
    try:
        os.fchmod(home_fd, 0o700)
    finally:
        os.close(home_fd)
    path = _settings_path()
    # re-tighten the store on every call, so perms loosened out-of-band (a
    # backup restore, a stray chmod, a loose umask) are repaired even when
    # the idempotent early return below skips the rewrite; the shared
    # guarded open (see _open_store) refuses a tampered store, so the
    # repair -- or the rewrite behind it -- can never retarget a file
    # outside the store
    store_fd = _open_store(path)
    if store_fd is not None:
        try:
            os.fchmod(store_fd, 0o600)
        finally:
            os.close(store_fd)
    # an already-trusted root skips the rewrite -- re-trusting is idempotent,
    # and not touching the store keeps repeated trust calls cheap
    if is_trusted(resolved):
        return resolved
    # the read-modify-write below loses concurrent entries without mutual
    # exclusion; the lock is a separate file because write_atomic replaces
    # settings.json by rename, so a lock on the settings inode would not survive
    # the write
    lock_path = home / '.settings.lock'
    lock_fd = _open_lock(lock_path)
    with os.fdopen(lock_fd, 'rb') as lock:
        # a plain blocking LOCK_EX wedges every later trust call behind one
        # stopped holder, silently and forever: poll instead, and refuse
        # naming the lock once the wait budget is spent
        deadline = time.monotonic() + _LOCK_TIMEOUT
        while True:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                break
            except BlockingIOError:
                if time.monotonic() >= deadline:
                    raise TimeoutError(
                        f'Timed out waiting for the trust-store lock:'
                        f' {diagnostic(lock_path)} (another `wiki trust` holds it;'
                        f' remove the lock if none does).'
                    ) from None
                time.sleep(_LOCK_POLL)
        # O_CREAT applies the mode at creation only (umask-masked): re-tighten
        # the surviving lock inode on every call, like the store and the home
        os.fchmod(lock_fd, 0o600)
        # strict: rewriting over a corrupt store would fold it into an empty
        # one and silently drop every trusted root -- refuse instead
        settings = _read_global_settings(strict=True)
        # strict admits a dict or no 'trusted' key at all, never another shape
        trusted = settings.get('trusted', {})
        now = wiki.core.wiki._now(dt.UTC)
        trusted[str(resolved)] = now.strftime('%Y-%m-%dT%H:%M:%SZ')
        settings['trusted'] = trusted
        content = json.dumps(settings, indent=2, sort_keys=True)
        wiki.util.fs.write_atomic(path, content + '\n')
        os.chmod(path, 0o600)
    return resolved


def load_wiki_class(
    root: pathlib.Path,
    default: type[Wiki] = Wiki,
) -> type[Wiki]:
    """Load the Wiki subclass named by ``.wiki/wiki.py``'s sole ``__all__`` entry.

    A ``.wiki/wiki.py`` hook runs arbitrary code with the user's
    privileges, so it executes only for a root the user has trusted via
    ``wiki trust``. An untrusted hook is refused (never silently ignored:
    a custom subclass changes indexing/formatting, so falling back to the
    base class could generate a wrong wiki). A hookless wiki needs no
    trust and always loads the default class.
    """
    config_path = root / WIKI_DIR / 'wiki.py'
    if not config_path.exists():
        return default
    if not is_trusted(root):
        raise PermissionError(
            f'Refusing to run untrusted wiki hook: {diagnostic(config_path)}\n'
            f'This wiki defines a {WIKI_DIR}/wiki.py that runs code with your'
            f' privileges.\nIf you trust this wiki, run `wiki trust`.'
        )
    spec = importlib.util.spec_from_file_location('_wiki', config_path)
    module = importlib.util.module_from_spec(spec)
    # a wiki that declares a subclass this environment cannot load must
    # fail naming the hook file, not with a bare import error
    try:
        spec.loader.exec_module(module)
    except Exception as e:
        raise RuntimeError(f'Failed to load {diagnostic(config_path)}: {e}') from e
    # the module's sole __all__ entry names the Wiki subclass to use
    names = getattr(module, '__all__', None)
    valid = isinstance(names, (list, tuple)) and len(names) == 1
    if not (valid and isinstance(names[0], str)):
        raise TypeError('wiki.py __all__ must name exactly one Wiki subclass.')
    result = getattr(module, names[0], None)
    if isinstance(result, type) and issubclass(result, Wiki):
        return result
    raise TypeError(f'{names[0]!r} is not a Wiki subclass.')


def resolve_wiki(
    path: Optional[str],
    *,
    fallbacks: Sequence[Callable[[], Optional[pathlib.Path]]] = (),
    default: type[Wiki] = Wiki,
    inside: Literal['resolve', 'refuse'] = 'resolve',
) -> Wiki:
    """Resolve a ``Wiki`` instance from a path or cwd.

    A resolved root is valid when it is declared (``.wiki/settings.json``)
    or at least indexed (``_index.md``) and -- when undeclared -- not
    enclosing a declared root of its own; a path inside an existing wiki
    (declared, or implied by a parent ``_index.md`` chain) resolves
    upward to the enclosing root with a notice, so the habitual
    root-relative ``--path`` works from inside the wiki too --
    ``inside='refuse'`` raises there instead, for a command whose entry
    argument is a write target a rebased root would silently relocate.
    A path that is itself a declared root names its own wiki (a
    vendored guest inside an excluding host), never the enclosing one.
    Corroboration diagnostics ride the resolution -- an undeclared tree
    (at its topmost index), a declared root missing its index, and an
    index chain extending above the declared root are each named on
    stderr rather than failing. ``fallbacks`` nominate a caller's roots
    (see :func:`resolve_wiki_root`); ``default`` is the ``Wiki`` class
    when no ``.wiki/wiki.py`` hook names one.
    """
    # a fallback can be a link into a wiki: climb from its target, but
    # keep the path through the link for the check before a write
    named_root = resolve_wiki_root(path, fallbacks=fallbacks).absolute()
    wiki_root = named_root.resolve()
    # diagnostics stream to stderr as they fire AND ride the instance as
    # typed notes (resolver_notices), so a machine consumer reads them
    # from lint --json instead of scraping the prose
    diagnostics: list[str] = []

    def _say(template: str, *paths: pathlib.Path) -> None:
        """Keep literal paths for lint --json and quote unsafe ones on stderr."""
        diagnostics.append(template.format(*paths))
        line = template.format(*(diagnostic(path) for path in paths))
        typer.echo(line, err=True)

    # a path inside an existing wiki is never itself a root: the command
    # would grow a second root index and rewrite name: paths relative to the
    # wrong root -- resolve upward to the enclosing root instead (scoped
    # work still goes through the entry argument); a path that is itself a
    # declared root names its own wiki (a vendored guest inside an excluding
    # host), never the enclosing one
    enclosing = None if _is_wiki_root(wiki_root) else enclosing_wiki_root(wiki_root)
    if enclosing is not None:
        if inside == 'refuse':
            raise _inside_wiki_error(enclosing)
        _say('{}: inside the wiki at {}; using that root', wiki_root, enclosing)
        wiki_root = enclosing
    declared = (wiki_root / WIKI_SETTINGS).is_file()
    # an undeclared enclosing wiki leaves no marker for the resolution
    # above: an ancestor index means the path sits inside an index chain,
    # so resolve upward the same way, to the chain's topmost index; an
    # indexed path climbs only a contiguous parent chain (a standalone
    # wiki under a stray outer index is its own topmost chain); a raw
    # path belongs to the nearest indexed ancestor's chain at any depth,
    # where update would adopt it -- the same climb cwd resolution runs,
    # so bare invocation and an explicit path agree
    if not declared:
        if (wiki_root / WIKI_INDEX).is_file():
            chain = wiki_root.parent
            if not (chain / WIKI_INDEX).is_file():
                chain = None
        else:
            chain = next(
                (
                    ancestor
                    for ancestor in wiki_root.parents
                    if (ancestor / WIKI_INDEX).is_file()
                ),
                None,
            )
        if chain is not None:
            enclosing = chain
            while (enclosing.parent / WIKI_INDEX).is_file():
                enclosing = enclosing.parent
            if inside == 'refuse':
                raise _inside_wiki_error(enclosing)
            _say('{}: inside the wiki at {}; using that root', wiki_root, enclosing)
            wiki_root = enclosing
    # the root is declared by its settings marker; a bare index tree is
    # tolerated with a notice, and anything less is not a wiki
    has_index = (wiki_root / WIKI_INDEX).is_file()
    if not (declared or has_index):
        raise _no_wiki_error(wiki_root)
    # never treat a path enclosing a declared wiki as an undeclared root:
    # the command would absorb the nested wiki, rewriting its name: paths
    # relative to the wrong root and planting a second settings marker
    if not declared:
        nested = _nested_wiki_root(wiki_root)
        if nested is not None:
            raise wiki.core.wiki._encloses_wiki_error(nested)
        # an undeclared wiki below an unindexed folder is islanded from
        # this tree -- its own root, not a subtree of one -- and only a
        # guessed root would sweep it up, so refuse rather than absorb
        island = _island_wiki_root(wiki_root)
        if island is not None:
            raise _islands_wiki_error(island)
    # corroboration diagnostics: name what resolution tolerated
    if not declared:
        # NOTE: only a marker path that holds nothing is missing -- update
        #   restores nothing at one that holds anything or cannot be reached,
        #   and the settings read names what stands there
        try:
            os.stat(wiki_root / WIKI_SETTINGS)
        except FileNotFoundError:
            _say(
                f'{{}}: {WIKI_SETTINGS} missing; restore it from git, or'
                ' run `wiki update` to recreate it with default settings',
                wiki_root,
            )
        except OSError:
            pass
    elif not has_index:
        _say(
            f'{{}}: wiki root is missing its {WIKI_INDEX};'
            ' restore it from git or run `wiki update` to rebuild it',
            wiki_root,
        )
    if declared and (wiki_root.parent / WIKI_INDEX).is_file():
        _say(
            '{} extends above the wiki root at'
            ' {} (a foreign or damaged outer index; the root is'
            f' declared by {WIKI_SETTINGS})',
            wiki_root.parent / WIKI_INDEX,
            wiki_root,
        )
    cls = load_wiki_class(wiki_root, default=default)
    result = cls(wiki_root)
    result._named_root = named_root
    result.resolver_notices = [ResolverNoticeEvent(text=text) for text in diagnostics]
    return result


def resolve_wiki_root(
    path: Optional[str] = None,
    *,
    fallbacks: Sequence[Callable[[], Optional[pathlib.Path]]] = (),
) -> pathlib.Path:
    """Resolve wiki root directory.

    An explicit ``path`` resolves as given. Otherwise the root is the
    ancestor (cwd included) declaring itself with ``.wiki/settings.json``;
    an undeclared index tree falls back to the topmost ``_index.md``
    chain above the nearest indexed ancestor (cwd included -- a raw
    folder of an undeclared wiki resolves like an explicit ``--path .``
    does, unless it holds a wiki of its own, which the climb must not
    hand to an outer tree), then to each ``fallbacks`` nomination in
    order, and a bare project falls back to ``{cwd}/wiki/``. A
    nomination wins only when declared or at least indexed -- an invalid
    one declines to the next.

    Raises:
        ValueError: If the cwd's ancestor chain declares two wiki roots.
        FileNotFoundError: If no wiki can be located from the cwd.

    """
    # explicit path
    if path:
        result = pathlib.Path(path).expanduser()
        if not result.is_absolute():
            result = pathlib.Path.cwd() / result
        return result.resolve()
    # the declared root wins: walk the ancestor chain for the settings
    # marker (past the first hit, so a nested shadow refuses loudly)
    cwd = pathlib.Path.cwd().resolve()
    roots = _wiki_roots((cwd, *cwd.parents))
    if roots:
        return roots[0]
    # undeclared tree: climb from the nearest indexed ancestor (cwd
    # included) to the topmost _index.md -- a raw (unindexed) folder of
    # an undeclared wiki resolves like an explicit `--path .` does,
    # instead of falling through to a different wiki entirely; a raw cwd
    # holding a wiki of its own is the one case the climb must decline:
    # it is a project directory, not a folder of the outer tree, and
    # climbing would hand its standalone wiki to that tree to absorb
    if not ((cwd / WIKI_INDEX).is_file() or _indexed_dir_below(cwd)):
        climb_from = next(
            (ancestor for ancestor in cwd.parents if (ancestor / WIKI_INDEX).is_file()),
            None,
        )
    elif (cwd / WIKI_INDEX).is_file():
        climb_from = cwd
    else:
        climb_from = None
    if climb_from is not None:
        result = climb_from
        while (result.parent / WIKI_INDEX).is_file():
            result = result.parent
        return result
    # caller-nominated roots: a nomination wins only when declared or at
    # least indexed (the same rule as the {cwd}/wiki fallback below), so a
    # stale nominator declines instead of masking a valid fallback
    for fallback in fallbacks:
        candidate = fallback()
        if candidate is None:
            continue
        if _is_wiki_root(candidate) or (candidate / WIKI_INDEX).is_file():
            return candidate
    # check for wiki/ in cwd (declared or at least indexed, matching the
    # validity rule in resolve_wiki, so a damaged declared wiki stays
    # reachable from the project root)
    wiki_dir = cwd / DEFAULT_WIKI_NAME
    if _is_wiki_root(wiki_dir) or (wiki_dir / WIKI_INDEX).is_file():
        return wiki_dir
    raise FileNotFoundError(
        f'Could not locate {WIKI_SETTINGS}, {WIKI_INDEX}, or'
        f' {DEFAULT_WIKI_NAME}/{WIKI_INDEX} from the'
        f' current directory.'
    )


def enclosing_wiki_root(path: pathlib.Path) -> Optional[pathlib.Path]:
    """Return the wiki root strictly above ``path``, if any.

    A directory is a wiki root when it holds ``.wiki/settings.json``;
    ``path`` itself is not checked -- being a wiki root is fine, being
    inside one is not.

    Raises:
        ValueError: If the ancestor chain declares two wiki roots.

    """
    roots = _wiki_roots(path.parents)
    if roots:
        return roots[0]
    return None


def refuse_nested_init(path: pathlib.Path) -> None:
    """Refuse to scaffold a wiki at a path enclosed by an existing wiki.

    The home directory is refused outright: its ``.wiki/settings.json``
    is the user-global trust store, so a wiki there would write its
    policy into that same file, and :func:`_is_wiki_root` exempts the
    path anyway -- the wiki would never resolve as a declared root.

    Raises:
        ValueError: If ``path`` is the home directory, or sits inside an
            enclosing wiki.

    """
    # refuse home directory
    if path.resolve() == pathlib.Path.home().resolve():
        raise ValueError(
            f'Cannot initialize a wiki at the home directory: {diagnostic(path)}'
            f' ({WIKI_SETTINGS} there is the user-global trust store).'
        )
    # nested wikis have no boundary -- the outer update would rewrite the
    # inner index and absorb its pages -- so refuse to scaffold one
    enclosing = enclosing_wiki_root(path)
    # an undeclared index tree is a wiki too (resolve_wiki_root's
    # fallback), so a bare ancestor _index.md chain encloses just the same
    # -- unless path is itself a declared root (a foreign or damaged
    # outer index is tolerated, matching resolve_wiki)
    if (enclosing is None) and not (path / WIKI_SETTINGS).is_file():
        for ancestor in path.parents:
            if (ancestor / WIKI_INDEX).is_file():
                enclosing = ancestor
                while (enclosing.parent / WIKI_INDEX).is_file():
                    enclosing = enclosing.parent
                break
    if enclosing is not None:
        raise ValueError(
            f'Cannot initialize inside the wiki at: {diagnostic(enclosing)}'
            f' (nested wikis are not supported).'
        )


def named_paths(path: Optional[str], root: pathlib.Path) -> list[pathlib.Path]:
    """Return each path a command names the wiki at ``root`` by, absolute.

    A writing command checks each symlink on these paths before its first
    write (:meth:`Wiki._check_links`). An explicit ``path`` names the
    wiki, read from the working folder where it is relative; with none,
    ``root`` is the path discovery selected before resolving symlinks,
    so a ``wiki`` folder counts only when discovery used it. Wherever the
    working folder is read, the path the shell reached it by counts too
    (:func:`_logical_cwd`), since the process sees only the folder a link
    on that path leads to.
    """
    named = []
    if path:
        given = pathlib.Path(path).expanduser()
        if given.is_absolute():
            return [given]
        named.append(pathlib.Path.cwd() / given)
    else:
        named.append(root)
    logical = _logical_cwd()
    if logical is not None:
        named.insert(0, logical)
    return named


def skill_targets(
    names: Sequence[str],
    source: Optional[pathlib.Path],
    *,
    project: bool,
) -> list[pathlib.Path]:
    """Prepare the distinct agent directories where the bundled skills go.

    Resolve both paths before the first write. Replacing a skill removes
    its entire tree, so neither the source nor another destination may
    depend on a path there. A package in an archive has no source
    directory on disk.

    Raises:
        ValueError: If a project link is unsafe or an install would
            overwrite the source or an agent's skills directory.
        RuntimeError: If the home directory cannot be determined.
        OSError: If a path cannot be resolved or a folder cannot be made.

    """
    agent_paths: list[pathlib.Path] = []
    listed: Optional[wiki.core.wiki._IndexLinks] = None
    if project:
        root = pathlib.Path.cwd()
        listed = {}
        # the shell may have entered the project through a committed link
        logical = _logical_cwd()
        if logical is not None:
            _skill_folder(logical, listed, None, agent_paths)
    else:
        # an empty HOME expands to the filesystem root
        if os.environ.get('HOME') == '':
            raise RuntimeError('Could not determine home directory.')
        root = pathlib.Path.home().absolute()
    targets: list[pathlib.Path] = []
    for agent in ('.claude', '.agents'):
        target = _skill_folder(root / agent / 'skills', listed, root, agent_paths)
        if target not in targets:
            targets.append(target)
    # Both copying and linking use the package's own path to the source.
    source_paths: list[pathlib.Path] = []
    if source is not None:
        source = source.absolute()
        source_paths.append(source)
        source = _skill_folder(source, None, None, source_paths)
        source.stat()

    def check() -> None:
        """Refuse an overlap before replacing any skill."""
        for target in targets:
            for name in names:
                dest = target / name
                if (source is not None) and (
                    _contains_folder(source, target)
                    or any(_contains_folder(dest, path) for path in source_paths)
                ):
                    raise ValueError(
                        f'Cannot install the skill: installing at {str(dest)!r} would'
                        ' overwrite the source skills.'
                    )
                if any(_contains_folder(dest, path) for path in agent_paths):
                    raise ValueError(
                        f'Cannot install the skill: installing at {str(dest)!r} would'
                        " overwrite an agent's skills directory."
                    )

    # Refuse known overlaps before creating anything. A missing directory
    # can alias a skill on a case-folding volume, which only the filesystem
    # can tell us once both destinations exist.
    check()
    if any(not target.is_dir() for target in targets):
        for target in targets:
            target.mkdir(parents=True, exist_ok=True)
        check()
    distinct: list[pathlib.Path] = []
    for target in targets:
        if not any(target.samefile(other) for other in distinct):
            distinct.append(target)
    return distinct


def refuse_irregular_git_inputs(path: pathlib.Path) -> None:
    """Refuse a git attributes or ignore file of ``path`` that is a FIFO.

    git reads the attributes files to wire the merge driver, and the
    ignore files to see whether ``.gitattributes`` has changes; its read
    of a FIFO in either place would wait for a writer, so such a file is
    refused before the command writes anything.

    Raises:
        ValueError: If one of those files is a FIFO.

    """
    inputs = GitInputs(path)
    inputs.refuse('attributes')
    inputs.refuse('ignores')


def configure_git_merge_driver(path: pathlib.Path) -> list[str]:
    """Wire git's wiki merge driver for the repo holding the wiki.

    Sets the ``merge.wiki`` config, maps ``_index.md`` files to the driver
    in the repository root's ``.gitattributes``, and maps every page in a
    ``.gitattributes`` in the wiki root itself, so Markdown outside the
    wiki keeps git's own merge and the rules set for it (working tree
    only -- the user commits both files). A wiki at the repository root
    carries both blocks in its one file. A no-op outside a git repo.
    The one-call form of :func:`read_merge_wiring` and
    :func:`write_merge_wiring`, which ``wiki init`` and ``wiki config``
    call apart, so the read comes before their first write.

    Args:
        path: The wiki root (also used to find the enclosing repo).

    Returns:
        One line for each ``.gitattributes`` left as it stands, naming
        the file, the reason and the mapping it lacks.

    """
    return write_merge_wiring(read_merge_wiring(path))


def read_merge_wiring(path: pathlib.Path) -> Optional[_MergeWiring]:
    """Read what :func:`configure_git_merge_driver` reads, writing nothing.

    ``wiki init`` and ``wiki config`` read the wiring before their first
    write, so an attributes file it cannot read refuses the run with the
    tree as it was. The wiki root ``path`` may not exist yet: git answers
    from the nearest folder that does, and a root below that folder is
    never the repository's top level.

    Args:
        path: The wiki root (also used to find the enclosing repo).

    Returns:
        The repository, with each ``.gitattributes`` the wiring maps, its
        name from the wiki root and the blocks it maps there; ``None``
        outside a git repo.

    Raises:
        ValueError: If a ``.gitattributes`` it maps is not a regular
            file, such as a FIFO, or is a symlink, naming it relative to
            ``path``.

    """
    # git answers for a root not made yet from the nearest folder that is
    start = path
    while not start.is_dir():
        start = start.parent
    # resolve enclosing git repo (no-op outside one); only git's line break
    # is dropped, since a top folder's name may end in white space
    cmd = ['rev-parse', '--show-toplevel']
    result = wiki.util.git._git(cmd, cwd=start, raw=True)
    if (result is None) or (result.returncode != 0):
        return None
    repo = pathlib.Path(os.fsdecode(result.stdout.removesuffix(b'\n')))
    # map index files at the root and pages in the wiki's own file; git names
    # the wiki's place in the repo (an empty prefix at the top level), so no
    # path comparison can misjudge a case-folded or symlinked spelling
    cmd = ['rev-parse', '--show-prefix']
    prefix = wiki.util.git._git(cmd, cwd=start, check=False)
    # a failed query names no place: map nothing rather than take it for the
    # top level, which would map every page in the repo
    if prefix is None:
        return _MergeWiring(repo=repo, files=[])
    # each file is named from the wiki root, as git's prefix places it
    if prefix or (start != path):
        depth = len(pathlib.PurePosixPath(prefix).parts)
        depth += len(path.relative_to(start).parts)
        shown = '../' * depth + '.gitattributes'
        files = [
            (repo / '.gitattributes', shown, [_INDEX_ATTRIBUTES]),
            (path / '.gitattributes', '.gitattributes', [_PAGE_ATTRIBUTES]),
        ]
    else:
        blocks = [_INDEX_ATTRIBUTES, _PAGE_ATTRIBUTES]
        files = [(repo / '.gitattributes', '.gitattributes', blocks)]
    # each file is read here only for its refusal: the write reads it again,
    # so an edit made while the command ran is appended to, never lost
    for file, shown, _ in files:
        _read_attributes(file, shown=shown)
    return _MergeWiring(repo=repo, files=files)


def write_merge_wiring(wiring: Optional[_MergeWiring]) -> list[str]:
    """Write the wiring :func:`read_merge_wiring` read.

    Args:
        wiring: The wiring read, ``None`` outside a git repo.

    Returns:
        One line for each ``.gitattributes`` left as it stands, naming
        the file, the reason and the mapping it lacks.

    """
    # outside a git repo there is nothing to wire
    if wiring is None:
        return []
    # name the merge driver
    cmd = [
        'config',
        'merge.wiki.name',
        'wiki merge (auto-resolve generated sections)',
    ]
    wiki.util.git._git(cmd, cwd=wiring.repo)
    # point the merge driver at the stable CLI entry point -- an absolute
    # path into the installing venv silently breaks on a rebuild/move
    cmd = [
        'config',
        'merge.wiki.driver',
        _MERGE_DRIVER,
    ]
    wiki.util.git._git(cmd, cwd=wiring.repo)
    # append the mapping each file lacks
    skipped = [
        _append_attributes(file, blocks, shown=shown)
        for file, shown, blocks in wiring.files
    ]
    return [line for line in skipped if line is not None]


# ------ events


class ResolverNoticeEvent(Event):
    """Emitted for a diagnostic wiki resolution tolerated or adjusted.

    The resolver's counterpart of the engine's notice events: upward
    resolution into an enclosing root, a missing settings marker or root
    index, and an index chain extending above a declared root each
    record one, so a machine consumer reads them typed instead of
    scraping the stderr prose.
    """

    text: str

    @property
    def description(self: ResolverNoticeEvent) -> str:
        """Return the recorded diagnostic line."""
        return self.text


# ------ helper classes


@dataclasses.dataclass(frozen=True)
class _MergeWiring:
    """What the wiring of git's merge driver reads before it writes."""

    # the top level of the repository holding the wiki
    repo: pathlib.Path
    # each .gitattributes mapped, with its name from the wiki root and its blocks
    files: list[tuple[pathlib.Path, str, list[tuple[str, str]]]]


class _Stderr:
    """The run's stderr, which drops a write its descriptor cannot take.

    Every other attribute is the wrapped stream's, save its ``buffer``,
    which would let a writer past the guard (see :func:`guard_stderr`).
    """

    def __init__(self: _Stderr, stream: TextIO) -> None:
        """Initialize the stream around ``stream``."""
        self._stream = stream
        #: whether a write met a pipe whose reader had gone
        self.closed_pipe = False
        #: whether such a write returns as if made, as a command's body needs
        self.carry_on = False

    def write(self: _Stderr, text: str) -> int:
        """Write ``text``, or drop it where the descriptor cannot take it."""
        # a pipe stays closed once its reader has gone: a later line fails as
        # the first did, though the null device took the stream's place
        if self.closed_pipe and (not self.carry_on):
            raise BrokenPipeError(errno.EPIPE, os.strerror(errno.EPIPE))
        self._guard(self._stream.write, text)
        return len(text)

    def flush(self: _Stderr) -> None:
        """Flush the stream, or drop what it holds where it cannot."""
        self._guard(self._stream.flush)

    def __getattr__(self: _Stderr, name: str) -> Any:
        """Return the wrapped stream's attribute ``name``."""
        # click writes to the buffer of a stream it holds misconfigured (an
        # ASCII encoding); with none, it writes to the stream
        if name == 'buffer':
            raise AttributeError(name)
        return getattr(self._stream, name)

    def _guard(self: _Stderr, call: Callable[..., Any], *args: Any) -> None:
        """Run ``call`` on the stream, past a descriptor that takes no write."""
        try:
            call(*args)
        except OSError as e:
            if e.errno not in (errno.EPIPE, errno.EBADF):
                raise
            # the bytes the stream still holds drain into the null device
            _point_at_null_device(self._stream)
            if e.errno == errno.EPIPE:
                self.closed_pipe = True
                if not self.carry_on:
                    raise


# ------ helper functions


@contextlib.contextmanager
def _run_past_closed_stderr(*, private: bool) -> Iterator[None]:
    """Run a command's body on past a stderr whose reader has gone.

    The body's lines to such a stderr are dropped. A public command's
    run then exits 0 however the body ended, as after a closed stdout,
    save an interrupt, whose line meets the closed pipe and exits 1, as
    typer exits on one, and a SIGTERM, SIGHUP or SIGQUIT, which ends the
    process by the signal (:func:`guard_stop_signals`). A private command
    keeps the body's outcome, the exit code its caller reads.
    """
    stderr = sys.stderr
    if not isinstance(stderr, _Stderr):
        yield
        return
    stderr.carry_on = True
    try:
        yield
    except (KeyboardInterrupt, _Terminated):
        raise
    except BaseException:
        if private or (not stderr.closed_pipe):
            raise
    finally:
        stderr.carry_on = False
    if (not private) and stderr.closed_pipe:
        # the body's own failed write to stdout is dropped above, and the text
        # stdout still holds fails again at the interpreter's exit flush,
        # which exits 120: point it at devnull, as the wrapper does; a stdout
        # that is None or closed holds nothing to flush
        if (sys.stdout is not None) and (not sys.stdout.closed):
            try:
                sys.stdout.flush()
            except OSError:
                _point_at_null_device(sys.stdout)
        raise SystemExit(0)


def _point_at_null_device(stream: TextIO) -> None:
    """Point the descriptor under ``stream`` at the null device.

    What the stream still holds then drains there, so neither a later
    write nor the interpreter's flush at exit fails on the same bytes.
    """
    devnull = os.open(os.devnull, os.O_WRONLY)
    fd = stream.fileno()
    os.dup2(devnull, fd)
    # os.open hands back the stream's own descriptor when that one was
    # closed under the stream: it then holds the null device and stays open
    if devnull != fd:
        os.close(devnull)


def _append_attributes(
    path: pathlib.Path,
    blocks: list[tuple[str, str]],
    *,
    shown: str,
) -> Optional[str]:
    """Append to ``path`` each attribute block whose mapping line it lacks.

    Existing bytes are never rewritten: each block follows the file's last
    line, set off by a blank line, in the file's own line ending (CRLF once
    it holds a CRLF line). A file with uncommitted changes, one git does
    not track and one whose status is unknown are left untouched so the
    wiring never entangles with the user's pending work.

    Args:
        path: The ``.gitattributes`` file to append to.
        blocks: Comment and mapping-line pairs, in the order they land.
        shown: The file's name relative to the wiki root, for a refusal.

    Returns:
        The line that says the file was left untouched and names each
        mapping line it lacks, or ``None`` when nothing was held back.

    """
    # git reads the file as bytes, in any encoding: a byte that is not UTF-8
    # rides through the append as it is, escaped here and restored at the write
    data = _read_attributes(path, shown=shown)
    current = (data or b'').decode('utf-8', errors='surrogateescape')
    lines = current.splitlines()
    missing = [block for block in blocks if block[1] not in lines]
    if not missing:
        return None
    # read without the optional index lock a plain status takes, which would
    # fail a concurrent git add or commit in the same repository; an untracked
    # file counts as pending work even where git ignores it
    cmd = [
        '--no-optional-locks',
        'status',
        '--porcelain',
        '--untracked-files=all',
        '--ignored',
        '--',
        f'./{path.name}',
    ]
    status = wiki.util.git._git(cmd, cwd=path.parent, check=False)
    # Status can miss a case alias or a path excluded from the checkout.
    # Require an empty index entry list for a new file, H for one git checks.
    confirmed = True
    if status == '':
        cmd = ['--no-optional-locks', 'ls-files', '-v', '--', f'./{path.name}']
        tracked = wiki.util.git._git(cmd, cwd=path.parent, check=False)
        confirmed = tracked == ('' if data is None else f'H {path.name}')
    if status != '' or not confirmed:
        mappings = ' and '.join(f"'{mapping}'" for _, mapping in missing)
        if status is None:
            reason, advice = 'git status failed', '.'
        elif not confirmed:
            reason, advice = 'git cannot confirm the file matches the index', '.'
        elif status.startswith('!! '):
            reason, advice = 'git ignores it', '.'
        else:
            reason = 'it has uncommitted changes'
            advice = '; commit the file, then run `wiki config`'
        return f'Skipping {diagnostic(path)}: {reason}, so wiki did not add {mappings}{advice}'
    eol = '\r\n' if '\r\n' in current else '\n'
    text = current
    for block in missing:
        if not text:
            prefix = ''
        elif text.endswith('\n'):
            prefix = eol
        else:
            prefix = eol + eol
        text += prefix + eol.join(block) + eol
    # write into the working tree only; the user stages and commits the file
    # (this command never touches the index)
    encoded = text.encode('utf-8', errors='surrogateescape')
    if data is None:
        try:
            wiki.util.fs.write_new(path, encoded)
        except FileExistsError:
            return f'Skipping {diagnostic(path)}: the file changed during setup.'
    elif _read_attributes(path, shown=shown) == data:
        wiki.util.fs.write_atomic(path, encoded)
    else:
        return f'Skipping {diagnostic(path)}: the file changed during setup.'
    return None


def _read_attributes(path: pathlib.Path, *, shown: str) -> Optional[bytes]:
    """Return the bytes of the ``.gitattributes`` ``path``, or None for a missing file.

    git reads the file as bytes, in any encoding. A file that is not
    regular, such as a FIFO, is refused before the read, named ``shown``,
    and so is a symlink: git reads no ``.gitattributes`` through a link,
    and the wiring would copy the link's target into the file it writes
    in the link's place.
    """
    try:
        return wiki.util.fs.read_regular(path, follow=False)
    except FileNotFoundError:
        return None
    except _NotRegularFileError:
        raise wiki.util.fs._not_regular_error(shown) from None
    except _SymlinkError:
        raise ValueError(f'Cannot read {shown} (a symlink).') from None


def _config_home() -> pathlib.Path:
    """Return the user-global config home (``~/.wiki``, ``$WIKI_CONFIG_DIR`` wins).

    A dedicated home dotdir mirrors the neighboring agent tools
    (``~/.claude``, ``~/.codex``) and the per-project ``.wiki/`` marker.
    The trust list lives here, outside any wiki -- an in-wiki marker
    would let a cloned/untrusted wiki vouch for itself.
    """
    override = os.environ.get(WIKI_CONFIG_DIR)
    if override:
        return pathlib.Path(override).expanduser()
    return pathlib.Path.home() / WIKI_DIR


def _settings_path() -> pathlib.Path:
    """Return the user-global settings file (``~/.wiki/settings.json``).

    The basename matches the per-project marker, so the global file is the
    plain counterpart of a project's ``.wiki/settings.json``;
    :func:`_is_wiki_root` exempts the config home from root detection so
    the shared name never declares ``$HOME`` a wiki root.
    """
    return _config_home() / pathlib.Path(WIKI_SETTINGS).name


def _open_config_home() -> int:
    """Open the config home as a directory, through its symlink guard.

    The one open the read path and the write path share, so both agree
    about what counts as the home: ``O_NOFOLLOW`` refuses a pre-planted
    symlink, which is the store attack one level up -- the home
    tightening would chmod its target, and ``O_NOFOLLOW`` on the store
    itself covers only the final component, so a redirected home would
    otherwise decide trust from a ``settings.json`` outside the store.
    The caller owns the returned descriptor.

    A home inside a wiki is refused outright: the store decides which
    wikis may run code, so a wiki holding it can vouch for itself --
    clone the repository, point the variable inside it, and its
    committed ``trusted`` map runs its own hook. Pointed at a wiki's own
    ``.wiki/``, the store and the wiki's declared-root marker are one
    file, which also merges the machine-local trust map into the
    repository's committed settings.

    Raises:
        FileNotFoundError: If the config home does not exist.
        PermissionError: If the config home is not a real directory, or
            sits inside a wiki.

    """
    home = _config_home()
    enclosing = _wiki_holding(home)
    if enclosing is not None:
        raise PermissionError(
            f'Refusing config home inside the wiki at: {diagnostic(enclosing)};'
            f' the trust store must live outside every wiki (point'
            f' {WIKI_CONFIG_DIR} elsewhere), or a wiki can vouch for itself.'
        )
    try:
        return os.open(home, os.O_RDONLY | os.O_NOFOLLOW | os.O_DIRECTORY)
    except OSError as e:
        if e.errno in (errno.ELOOP, errno.ENOTDIR):
            raise PermissionError(
                f'Refusing symlinked config home: {diagnostic(home)}'
                f' (point {WIKI_CONFIG_DIR} at the real directory).'
            ) from e
        raise


def _wiki_holding(home: pathlib.Path) -> Optional[pathlib.Path]:
    """Return the wiki enclosing config home ``home``, if any.

    Indexed content above the home is the signal: a wiki root carries an
    ``_index.md``, so an ancestor holding one means the store lives
    inside a wiki's tree. A declared-but-index-less root (a damaged or
    half-initialized tree) counts too -- except through the home's own
    marker, since the default ``~/.wiki/settings.json`` is the store
    itself, not a declaration that the home directory is a wiki.
    """
    resolved = home.expanduser().resolve()
    for ancestor in resolved.parents:
        if (ancestor / WIKI_INDEX).is_file():
            return ancestor
        if (ancestor / WIKI_DIR).resolve() == resolved:
            continue
        if (ancestor / WIKI_SETTINGS).is_file():
            return ancestor
    return None


def _open_store(path: pathlib.Path) -> Optional[int]:
    """Open the trust store through its tamper guards; ``None`` when absent.

    The one open the read path and the permission self-heal share, so
    both agree about what counts as the store: it is opened relative to
    the guarded config home (see :func:`_open_config_home`), then
    ``O_NOFOLLOW`` refuses a pre-planted symlink (a shared
    ``WIKI_CONFIG_DIR`` can never redirect a trust decision onto a file
    outside the store), the ``st_nlink`` probe a second name for the
    store's inode (a name the ``0700`` home does not cover), the
    ``S_ISREG`` probe any non-regular file -- opened ``O_NONBLOCK``, so a
    planted FIFO is refused outright instead of blocking every
    invocation on a writer that never comes -- and the mode probe a
    store any other local user may write, whose contents decide which
    wikis run code and so cannot be repaired by re-tightening. Each
    refusal names the path in plain language, ``EACCES`` included.
    """
    try:
        home_fd = _open_config_home()
    except FileNotFoundError:
        return None
    try:
        fd = os.open(
            path=path.name,
            flags=os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
            dir_fd=home_fd,
        )
    except FileNotFoundError:
        return None
    except OSError as e:
        if e.errno == errno.ELOOP:
            raise PermissionError(
                f'Refusing symlinked trust store: {diagnostic(path)}'
            ) from e
        if e.errno == errno.EACCES:
            raise PermissionError(
                f'Cannot read the trust store: {diagnostic(path)} (check its permissions).'
            ) from e
        raise
    finally:
        os.close(home_fd)
    try:
        status = os.fstat(fd)
        if not stat.S_ISREG(status.st_mode):
            raise PermissionError(
                f'Trust store is not a regular file: {diagnostic(path)};'
                f' remove it and re-run `wiki trust`.'
            )
        if status.st_nlink > 1:
            raise PermissionError(
                f'Refusing hard-linked trust store: {diagnostic(path)}'
            )
        if status.st_mode & (stat.S_IWGRP | stat.S_IWOTH):
            raise PermissionError(
                f'Refusing group- or world-writable trust store: {diagnostic(path)}'
                f' (mode {stat.S_IMODE(status.st_mode):04o});'
                f' remove it and re-run `wiki trust`.'
            )
    except BaseException:
        os.close(fd)
        raise
    return fd


def _open_lock(path: pathlib.Path) -> int:
    """Open the trust-store lock through the store's tamper guards.

    The lock is a real file in the config home, so it gets the store's
    custody: ``O_NOFOLLOW`` refuses a pre-planted symlink, the
    ``st_nlink`` probe a second name for the inode -- which the per-call
    ``fchmod`` would otherwise re-mode outside the store -- and the
    ``S_ISREG`` probe any non-regular file, opened ``O_NONBLOCK`` so a
    planted FIFO is refused rather than taken for a lock ``flock`` cannot
    hold. The mode is not probed: unlike the store the lock carries no
    content, so re-tightening it is the whole repair. Read-only is
    enough -- ``flock`` and ``fchmod`` need no write access, and a
    writable descriptor on a foreign inode is one more thing to lose.
    """
    unusable = (
        f'Trust-store lock is not a regular file: {diagnostic(path)};'
        f' remove it and re-run `wiki trust`.'
    )
    try:
        fd = os.open(
            path=path,
            flags=os.O_RDONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK,
            mode=0o600,
        )
    except OSError as e:
        if e.errno == errno.ELOOP:
            raise PermissionError(
                f'Refusing symlinked trust-store lock: {diagnostic(path)}'
            ) from e
        # a directory refuses the O_CREAT open outright on Linux, and opens
        # for the S_ISREG probe below on macOS: name it the same way on both
        if e.errno == errno.EISDIR:
            raise PermissionError(unusable) from e
        raise
    try:
        status = os.fstat(fd)
        if not stat.S_ISREG(status.st_mode):
            raise PermissionError(unusable)
        if status.st_nlink > 1:
            raise PermissionError(
                f'Refusing hard-linked trust-store lock: {diagnostic(path)}'
            )
    except BaseException:
        os.close(fd)
        raise
    return fd


def _read_global_settings(*, strict: bool = False) -> dict:
    """Load the user-global settings, through the store's tamper guards.

    An absent store reads as empty, and corruption -- unparseable JSON,
    undecodable bytes, or a shape a rewrite would destroy -- tolerantly
    reads as empty too -- fail-safe, nothing is trusted -- unless
    ``strict`` is set, which raises on corruption instead: a caller about
    to rewrite the store (``trust_root``) must never fold a corrupt store
    into an empty one and silently drop every trusted root. A blank store
    is the exception: it holds no roots, so a rewrite drops nothing and
    strict reads it as absent rather than wedging every trust call behind
    a manual repair. A tampered store (a symlinked, hard-linked,
    non-regular, or other-writable file) always raises: the write path
    refuses it, and a trust decision must never be read through what a
    trust write would refuse.
    """
    path = _settings_path()
    fd = _open_store(path)
    if fd is None:
        return {}
    stakes = (
        ' repair or remove it before re-trusting'
        ' (a rewrite would drop every trusted root).'
    )
    with os.fdopen(fd, 'r', encoding='utf-8') as handle:
        try:
            content = handle.read()
            # an empty (or whitespace-only) store is a zeroed file, not a
            # loss waiting to happen: a truncated restore or a bootstrap
            # `touch` must not block every trust call until a human rm's it
            if not content.strip():
                return {}
            result = json.loads(content)
        # undecodable bytes are corruption too, and escape json's own error
        except (UnicodeDecodeError, json.JSONDecodeError) as e:
            if strict:
                if isinstance(e, UnicodeDecodeError):
                    reason = wiki.exceptions._invalid_utf8(e)
                else:
                    reason = e
                raise ValueError(
                    f'Trust store is corrupt: {diagnostic(path)} ({reason});{stakes}'
                ) from e
            return {}
    if not isinstance(result, dict):
        if strict:
            raise ValueError(
                f'Trust store is corrupt: {diagnostic(path)}'
                f' (top level is not an object);{stakes}'
            )
        return {}
    # a wrong-shaped 'trusted' is the one the rewrite would silently discard,
    # so strict refuses it exactly as it refuses a wrong-shaped top level
    if strict and not isinstance(result.get('trusted', {}), dict):
        raise ValueError(
            f'Trust store is corrupt: {diagnostic(path)}'
            f' (trusted is not an object);{stakes}'
        )
    return result


def _logical_cwd() -> Optional[pathlib.Path]:
    """Return the working folder as the shell reached it, from ``PWD``, or ``None``.

    A shell keeps in ``PWD`` the path it reached the working folder by,
    which may pass through a symlink the folder's own path does not show.
    ``PWD`` counts only where it is absolute, holds no ``.`` or ``..``
    part and names the working folder, as ``pwd -L`` reads it; a process
    started in a folder with no such ``PWD`` has no path but the folder's
    own.
    """
    pwd = os.environ.get('PWD', '')
    if not os.path.isabs(pwd) or ({'.', '..'} & set(pwd.split('/'))):
        return None
    try:
        named = os.stat(pwd)
        here = os.stat('.')
    except OSError:
        return None
    if (named.st_dev, named.st_ino) != (here.st_dev, here.st_ino):
        return None
    return pathlib.Path(pwd)


def _skill_folder(
    path: pathlib.Path,
    listed: Optional[wiki.core.wiki._IndexLinks],
    root: Optional[pathlib.Path],
    required: list[pathlib.Path],
) -> pathlib.Path:
    """Resolve a folder and record the paths needed to reach it.

    In a project, check every link on the route, including those in the
    target of an untracked link. A home install follows the user's links
    even when a dotfiles repository tracks them.
    """
    # let the filesystem reject loops, but allow a new destination
    with contextlib.suppress(FileNotFoundError):
        path.stat()
    pending = list(reversed(path.parts))
    folder = pathlib.Path('/')
    while pending:
        part = pending.pop()
        if part == '..':
            # A folder before .. must exist and survive the install, even
            # though the resolved path does not name it.
            (folder / '..').stat()
            required.append(folder)
            folder = folder.parent
            continue
        path = folder / part
        try:
            found = path.lstat()
        except FileNotFoundError:
            folder = path
            continue
        if not stat.S_ISLNK(found.st_mode):
            if not stat.S_ISDIR(found.st_mode):
                raise NotADirectoryError(
                    errno.ENOTDIR, os.strerror(errno.ENOTDIR), str(path)
                )
            folder = path
            continue
        if listed is not None:
            _check_skill_link(path, found, listed, root)
        # replacing an installed skill must not remove a link on the
        # way to the source or either agent's directory
        required.append(path)
        pending.extend(reversed(path.readlink().parts))
    required.append(folder)
    return folder


def _check_skill_link(
    path: pathlib.Path,
    found: os.stat_result,
    listed: wiki.core.wiki._IndexLinks,
    root: Optional[pathlib.Path],
) -> None:
    """Refuse a committed link except one between the two skills folders."""
    if root is None:
        shown = repr(str(path))
        remedy = 'enter its folder with `cd -P`'
    else:
        remedy = 'share the folder through a symlink git does not track'
        shown = str(path.relative_to(root)) if path.is_relative_to(root) else str(path)
        if not shown.isprintable():
            shown = repr(shown)
        for agent, other in (('.claude', '.agents'), ('.agents', '.claude')):
            if (path == root / agent / 'skills') and _shares_skills(
                path, root / other / 'skills', listed
            ):
                return
    tracked = wiki.core.wiki._link_tracking(path, found, listed)
    if isinstance(tracked, str):
        raise ValueError(
            f'Cannot install the skill: {shown} is a symlink, and git could not'
            f' tell whether it is tracked ({tracked}).'
        )
    if tracked:
        target = os.path.realpath(path)
        raise ValueError(
            f'Cannot install the skill: {shown} is a symlink git tracks. This'
            f' link leads to {target!r}; if you made it, {remedy}.'
        )


def _contains_folder(parent: pathlib.Path, child: pathlib.Path) -> bool:
    """Check containment also where the volume folds case or normalization."""
    if child.is_relative_to(parent):
        return True
    if parent.is_symlink():
        return child.is_symlink() and os.path.samestat(parent.lstat(), child.lstat())
    if not parent.is_dir():
        return False
    return any(
        folder.is_dir() and folder.samefile(parent)
        for folder in (child, *child.parents)
    )


def _shares_skills(
    link: pathlib.Path,
    counterpart: pathlib.Path,
    listed: wiki.core.wiki._IndexLinks,
) -> bool:
    """Return ``True`` if the skills folder ``link`` leads to ``counterpart``, the other agent's.

    Where the counterpart stands, the two are compared by device and inode,
    so a link that leads there by any route counts, and one that leads to
    another folder, such as the other agent's own folder or a look-alike
    in another project, does not. A counterpart that is itself a link
    counts as the project's own only where git does not track it, as its
    own check then follows it as the user's; one git tracks, or cannot
    tell of, is no folder of the project's own, as two skills folders
    committed as links to one folder outside it show, so the pair is
    judged as any links are. Where nothing stands there yet, as the
    install makes it, the link's resolved path must be the counterpart's,
    whose parent is then the project's real folder of the other agent.
    """
    try:
        there = os.lstat(counterpart)
    except OSError:
        return os.path.realpath(link) == os.path.realpath(counterpart)
    if stat.S_ISLNK(there.st_mode):
        if wiki.core.wiki._link_tracking(counterpart, there, listed) is not False:
            return False
        try:
            there = os.stat(counterpart)
        except OSError:
            return os.path.realpath(link) == os.path.realpath(counterpart)
    try:
        here = os.stat(link)
    except OSError:
        return False
    return (here.st_dev, here.st_ino) == (there.st_dev, there.st_ino)


def _wiki_roots(chain: Iterable[pathlib.Path]) -> list[pathlib.Path]:
    """Collect the declared wiki roots along ``chain``, nearest first.

    The walk continues past the first marker so a nested root shadowing a
    real one is detected: two markers on one chain make every command ambiguous.

    Raises:
        ValueError: If ``chain`` declares more than one wiki root.

    """
    result = [ancestor for ancestor in chain if _is_wiki_root(ancestor)]
    if len(result) > 1:
        raise ValueError(
            f'Ambiguous wiki root: {diagnostic(result[0])} is nested inside the wiki at'
            f' {diagnostic(result[-1])} (two {WIKI_SETTINGS} markers on one path).'
        )
    return result


def _is_wiki_root(path: pathlib.Path) -> bool:
    """Return ``True`` if ``path`` holds the declared-root settings marker.

    Two directories are exempt, both because a trust store there is
    indistinguishable from a root marker. The home directory is never a
    wiki root: ``~/.wiki/settings.json`` is the default store, so a
    ``$HOME`` that read as a root would enclose every wiki beneath it and
    refuse every command. The active config home is exempt wherever
    ``WIKI_CONFIG_DIR`` points it -- and the home exemption stands on its
    own, since an override leaves the default store in place.
    """
    # compare through realpath on both sides: candidates arrive resolved, so
    # an unresolved home or config home under a symlink would never match
    # and the trust store would declare its parent a wiki root, and
    # Path.resolve() raises on a symlink loop before 3.13 where realpath
    # returns the path; the marker probe goes through os.path for the same
    # reason, reading an unsearchable folder as no marker rather than raising
    home = pathlib.Path(os.path.realpath(pathlib.Path.home()))
    if pathlib.Path(os.path.realpath(path)) == home:
        return False
    config_home = pathlib.Path(os.path.realpath(_config_home()))
    if pathlib.Path(os.path.realpath(path / WIKI_DIR)) == config_home:
        return False
    return os.path.isfile(path / WIKI_SETTINGS)


def _inside_wiki_error(enclosing: pathlib.Path) -> ValueError:
    """Build the inside-an-enclosing-wiki error, naming the enclosing root."""
    return ValueError(
        f'Path is inside the wiki at: {diagnostic(enclosing)};'
        f' pass --path {diagnostic(enclosing)} and the root-relative name.'
    )


def _islands_wiki_error(island: pathlib.Path) -> ValueError:
    """Build the encloses-an-islanded-wiki error, naming the island."""
    return ValueError(
        f'Path encloses the wiki at: {diagnostic(island)}, islanded from this tree by an'
        f' unindexed folder; run the command with --path {diagnostic(island)}, or index'
        f' the folder between them to make it part of this wiki.'
    )


def _no_wiki_error(root: pathlib.Path) -> NotADirectoryError:
    """Build the no-wiki-at-root error, naming the missing markers."""
    return NotADirectoryError(
        f'No wiki at: {diagnostic(root)} (missing {WIKI_SETTINGS} and {WIKI_INDEX}).'
    )


def _indexed_dir_below(path: pathlib.Path) -> Optional[pathlib.Path]:
    """Return the first indexed directory strictly below ``path``, if any.

    A raw folder holding one is a project directory rather than a folder
    of an outer tree, so cwd resolution declines to climb past it (see
    :func:`resolve_wiki_root`). Dot directories are pruned and symlinked
    directories are never followed, matching the walk.
    """
    for dirpath, dirnames, _ in os.walk(path):
        dirnames[:] = sorted(d for d in dirnames if not d.startswith('.'))
        for dirname in dirnames:
            result = pathlib.Path(dirpath) / dirname
            if (result / WIKI_INDEX).is_file():
                return result
    return None


def _island_wiki_root(root: pathlib.Path) -> Optional[pathlib.Path]:
    """Return the first wiki islanded below ``root`` by an index gap.

    ``root``'s own tree is the contiguously indexed one: every folder of
    a healthy wiki carries an ``_index.md``, so an indexed directory
    reached only through an unindexed one is a separate wiki that
    happens to live inside this path -- a vendored or nested checkout.
    Sweeping it would rewrite its ``name:`` paths against the wrong
    root, so a resolution that only guessed this root refuses instead. A
    brand-new raw folder with nothing indexed below it opens no island,
    which is the ordinary pre-update state.
    """
    stack = [(root, True)]
    while stack:
        folder, attached = stack.pop()
        for child in sorted(folder.iterdir()):
            if child.name.startswith('.') or child.is_symlink():
                continue
            if not child.is_dir():
                continue
            indexed = (child / WIKI_INDEX).is_file()
            # an indexed directory under a gap is another wiki's root
            if indexed and not attached:
                return child
            stack.append((child, attached and indexed))
    return None


def _nested_wiki_root(path: pathlib.Path) -> Optional[pathlib.Path]:
    """Return the first declared wiki root strictly below ``path``, if any."""
    for dirpath, dirnames, _ in os.walk(path):
        # prune dot-dirs; each surviving child is probed for its own
        # settings marker directly, so .wiki itself needs no descent
        dirnames[:] = [d for d in dirnames if not d.startswith('.')]
        for dirname in dirnames:
            result = pathlib.Path(dirpath) / dirname
            if _is_wiki_root(result):
                return result
    return None
