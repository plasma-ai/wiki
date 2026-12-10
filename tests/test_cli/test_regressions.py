"""Regression tests pinning ``wiki`` CLI behaviors."""

from __future__ import annotations

import errno
import os
import pathlib
import shutil
import subprocess
from typing import Optional

import pytest

from tests._helpers import WIKI, _env
from wiki.constants import OFFLINE_MODE, WIKI_FREEZE_TIME

from .conftest import _needs_wiki, _wiki

__all__ = [
    'test_not_found_message_is_clean',
    'test_broken_pipe_is_quiet',
    'test_stdout_that_cannot_take_the_output_fails_on_one_line',
    'test_help_that_stdout_cannot_take_exits_1_silently',
    'test_error_with_stdout_closed_fails_on_one_line',
    'test_closed_stderr_never_stops_a_command',
    'test_closed_stderr_with_stdout_lost_too_exits_quietly',
]

pytestmark = _needs_wiki


# ------ output behaviors


def test_not_found_message_is_clean(tmp_path: pathlib.Path) -> None:
    """The no-wiki message has no mid-path repr quotes."""
    result = _wiki(tmp_path, 'map')
    combined = result.stdout + result.stderr
    assert "wiki/'_index.md'" not in combined
    assert 'wiki/_index.md' in combined


def test_broken_pipe_is_quiet(tmp_path: pathlib.Path) -> None:
    """A downstream reader closing early (``read ... | head``) stays quiet.

    Piping into ``head``/``less`` is the default way to skim large output, so
    the closed pipe must end the command successfully instead of spilling
    'Error: [Errno 32] Broken pipe' and failing the pipeline.
    """
    root = tmp_path / 'wiki'
    assert _wiki(tmp_path, 'init', '--path', str(root)).returncode == 0
    # a page far past the 64KB pipe buffer, so the write outlives the reader
    body = 'filler prose line\n' * 30_000
    (root / 'big.md').write_text(
        f'---\nname: big\ndesc: Big.\n---\n\n# big\n\n{body}',
        encoding='utf-8',
    )
    # pipefail surfaces the wiki side's exit status through the pipeline
    script = f'set -o pipefail; "{WIKI}" read big --path "{root}" | head -n 2'
    result = subprocess.run(
        ['bash', '-c', script],
        capture_output=True,
        text=True,
        env=_env(),
    )
    assert result.returncode == 0, result.stderr
    assert 'name: big' in result.stdout
    assert 'Broken pipe' not in result.stderr
    assert 'BrokenPipeError' not in result.stderr


@pytest.mark.parametrize(
    argnames=('target', 'code', 'reason'),
    argvalues=[
        ('read-only', errno.EBADF, os.strerror(errno.EBADF)),
        ('full-pipe', errno.EAGAIN, 'write could not complete without blocking'),
        pytest.param(
            'full-device',
            errno.ENOSPC,
            os.strerror(errno.ENOSPC),
            marks=pytest.mark.skipif(
                not os.path.exists('/dev/full'),
                reason='needs /dev/full',
            ),
        ),
    ],
    ids=['read-only', 'full-pipe', 'full-device'],
)
def test_stdout_that_cannot_take_the_output_fails_on_one_line(
    tmp_path: pathlib.Path,
    target: str,
    code: int,
    reason: str,
) -> None:
    """A stdout that refuses a command's output ends the run with one ``Error:`` line and exit 2.

    The output the stream still holds is dropped, so the interpreter's own
    flush at exit neither reports the failure again nor exits 120.
    """
    root = tmp_path / 'wiki'
    assert _wiki(tmp_path, 'init', '--path', str(root)).returncode == 0
    held, stdout = _stdout_that_refuses(tmp_path, target)
    try:
        result = subprocess.run(
            [WIKI, 'map', '--path', str(root)],
            stdout=stdout,
            stderr=subprocess.PIPE,
            text=True,
            env=_env(),
        )
    finally:
        os.close(stdout)
        if held is not None:
            os.close(held)
    assert result.returncode == 2, result.stderr
    assert result.stderr == f'Error: [Errno {code}] {reason}\n'


@pytest.mark.parametrize(
    argnames='target',
    argvalues=[
        'read-only',
        'full-pipe',
        pytest.param(
            'full-device',
            marks=pytest.mark.skipif(
                not os.path.exists('/dev/full'),
                reason='needs /dev/full',
            ),
        ),
    ],
)
@pytest.mark.parametrize(
    argnames='args',
    argvalues=[('--version',), ('--help',), ('read', '--help')],
    ids=['version', 'help', 'command-help'],
)
def test_help_that_stdout_cannot_take_exits_1_silently(
    tmp_path: pathlib.Path,
    target: str,
    args: tuple[str, ...],
) -> None:
    """Help or the version that stdout refuses ends the run with exit 1 and no output.

    The run ends as it does when a reader closes stdout's pipe: the text
    the stream still holds is dropped, so the interpreter neither prints
    a traceback nor fails its own flush at exit.
    """
    held, stdout = _stdout_that_refuses(tmp_path, target)
    try:
        result = subprocess.run(
            [WIKI, *args],
            stdout=stdout,
            stderr=subprocess.PIPE,
            text=True,
            env=_env(),
        )
    finally:
        os.close(stdout)
        if held is not None:
            os.close(held)
    assert result.returncode == 1, result.stderr
    assert result.stderr == ''


def test_error_with_stdout_closed_fails_on_one_line(tmp_path: pathlib.Path) -> None:
    """A command error with stdout closed at startup prints its one ``Error:`` line.

    A launcher such as cron can start a command with no stdout at all, which
    the interpreter holds as no stream, so the error ends the run as it does
    with stdout open: one line and exit 2.
    """
    root = tmp_path / 'wiki'
    assert _wiki(tmp_path, 'init', '--path', str(root)).returncode == 0
    opened = _wiki(tmp_path, 'read', 'nosuch', '--path', str(root))
    assert opened.returncode == 2, opened.stderr
    assert opened.stderr.startswith('Error: ')
    assert opened.stderr.count('\n') == 1, opened.stderr

    script = f'"{WIKI}" read nosuch --path "{root}" 1>&-'
    result = subprocess.run(
        ['bash', '-c', script],
        stderr=subprocess.PIPE,
        text=True,
        env=_env(),
    )
    assert result.returncode == 2, result.stderr
    assert result.stderr == opened.stderr


# the instant every planted stamp and every frozen clock holds
_INSTANT = '2026-01-02T03:04:05Z'


@pytest.mark.parametrize(
    argnames=('stderr', 'args', 'overlay', 'code', 'writes'),
    argvalues=[
        # a pipe whose reader has gone
        ('closed-pipe', ('update', '--full'), {}, 0, True),
        ('closed-pipe', ('update', '--full'), {WIKI_FREEZE_TIME: _INSTANT}, 0, True),
        ('closed-pipe', ('update', '--full'), {'PYTHONIOENCODING': 'ascii'}, 0, True),
        ('closed-pipe', ('update', '--check'), {}, 0, False),
        ('closed-pipe', ('lint',), {}, 0, False),
        ('closed-pipe', ('read', 'nosuch'), {WIKI_FREEZE_TIME: _INSTANT}, 0, False),
        ('closed-pipe', ('read', 'nosuch'), {}, 1, False),
        ('closed-pipe', ('read', '--bogus'), {}, 1, False),
        ('closed-pipe', (), {}, 1, False),
        # a descriptor closed at startup
        ('closed', ('update', '--full'), {}, 0, True),
        ('closed', ('config',), {}, 0, False),
        ('closed', ('read', '--bogus'), {}, 2, False),
        # a descriptor open only for reading
        ('unwritable', ('update', '--full'), {}, 0, True),
        ('unwritable', ('lint',), {}, 1, False),
        ('unwritable', ('read', 'nosuch'), {}, 2, False),
        ('unwritable', ('read', '--bogus'), {}, 2, False),
        ('unwritable', (), {}, 2, False),
    ],
    ids=[
        'closed-pipe-update-full',
        'closed-pipe-update-full-frozen',
        'closed-pipe-update-full-ascii',
        'closed-pipe-update-check',
        'closed-pipe-lint',
        'closed-pipe-error-frozen',
        'closed-pipe-error',
        'closed-pipe-usage-error',
        'closed-pipe-no-command',
        'closed-update-full',
        'closed-config',
        'closed-usage-error',
        'unwritable-update-full',
        'unwritable-lint',
        'unwritable-error',
        'unwritable-usage-error',
        'unwritable-no-command',
    ],
)
def test_closed_stderr_never_stops_a_command(
    tmp_path: pathlib.Path,
    stderr: str,
    args: tuple[str, ...],
    overlay: dict[str, str],
    code: int,
    writes: bool,
) -> None:
    """A stderr that takes no write leaves the command's work and stdout whole.

    A pipe whose reader has gone, a descriptor closed at startup and one
    open only for reading each drop what the run says on stderr. A
    command runs to its end, and after a closed pipe its run exits 0, as
    after a closed stdout; the line that reports how a run ended, a
    usage error included, exits 1 when it is the write that finds the
    pipe closed. A closed or unwritable descriptor changes no exit code.
    HOME is the test's tmp dir, so no real global settings reach the run.
    """
    root = tmp_path / 'wiki'
    argv = [WIKI, *args, '--path', str(root)] if args else [WIKI]
    env = _env(
        overlay={
            'HOME': str(tmp_path),
            OFFLINE_MODE: 'true',
            WIKI_FREEZE_TIME: None,
            **overlay,
        },
    )
    # the same run with stderr open: its stdout is the one the run keeps
    _plant_stale_link(tmp_path, root)
    opened = subprocess.run(argv, capture_output=True, text=True, env=env)
    _plant_stale_link(tmp_path, root)
    # open the stderr the case names
    if stderr == 'closed':
        argv = ['bash', '-c', 'exec "$@" 2>&-', 'bash', *argv]
        target = None
    elif stderr == 'closed-pipe':
        reader, target = os.pipe()
        os.close(reader)
    else:
        (tmp_path / 'err').touch()
        target = os.open(tmp_path / 'err', os.O_RDONLY)
    try:
        result = subprocess.run(
            argv,
            stdout=subprocess.PIPE,
            stderr=target,
            text=True,
            env=env,
        )
    finally:
        if target is not None:
            os.close(target)
    assert result.returncode == code, result.stdout
    assert result.stdout == opened.stdout
    if writes:
        assert '[[page|page]]' in (root / '_index.md').read_text(encoding='utf-8')


@pytest.mark.parametrize(
    argnames=('stdout', 'stderr', 'args', 'code'),
    argvalues=[
        # stdout lost too, after the run says a line into stderr's closed pipe
        ('same-pipe', 'closed-pipe', ('lint',), 0),
        ('read-only', 'closed-pipe', ('lint',), 0),
        ('full-pipe', 'closed-pipe', ('lint',), 0),
        # stdout closed at startup, the line that ends the run meeting the pipe
        ('closed', 'closed-pipe', ('read', 'nosuch'), 1),
        ('closed', 'closed-pipe', (), 1),
        # help into a closed stdout pipe, stderr closed at startup
        ('closed-pipe', 'closed', ('read', '--help'), 1),
    ],
    ids=[
        'same-pipe-lint',
        'read-only-lint',
        'full-pipe-lint',
        'closed-error',
        'closed-no-command',
        'closed-pipe-command-help',
    ],
)
def test_closed_stderr_with_stdout_lost_too_exits_quietly(
    tmp_path: pathlib.Path,
    stdout: str,
    stderr: str,
    args: tuple[str, ...],
    code: int,
) -> None:
    """A run that loses stdout as well as stderr ends on its exit code alone.

    Neither stream fails again at the interpreter's flush at exit, which
    would exit 120: a command that said a line into stderr's closed pipe
    exits 0 whatever stdout refused, as ``wiki lint 2>&1 | head`` does,
    and a line that ends the run, help included, exits 1 when it meets a
    closed pipe. HOME is the test's tmp dir, so no real global settings
    reach the run.
    """
    root = tmp_path / 'wiki'
    argv = [WIKI, *args, '--path', str(root)] if args else [WIKI]
    env = _env(overlay={'HOME': str(tmp_path), WIKI_FREEZE_TIME: None})
    _plant_stale_link(tmp_path, root)
    # open the two streams the case names: a closed one at startup by the
    # shell, a pipe with its read end closed, or one that refuses a write
    redirects = ''
    held = None
    reader, pipe = os.pipe()
    os.close(reader)
    if stdout == 'closed':
        redirects, target = ' >&-', None
    elif stdout in ('same-pipe', 'closed-pipe'):
        target = pipe
    else:
        held, target = _stdout_that_refuses(tmp_path, stdout)
    if stderr == 'closed':
        redirects += ' 2>&-'
    if redirects:
        argv = ['bash', '-c', f'exec "$@"{redirects}', 'bash', *argv]
    try:
        result = subprocess.run(argv, stdout=target, stderr=pipe, env=env)
    finally:
        os.close(pipe)
        if target not in (None, pipe):
            os.close(target)
        if held is not None:
            os.close(held)
    assert result.returncode == code


# ------ helpers


def _plant_stale_link(tmp_path: pathlib.Path, root: pathlib.Path) -> None:
    """Lay out a wiki at ``root`` whose index lacks a page that holds a stale link.

    Every stamp is ``_INSTANT``, so two plantings are the same bytes, and
    the wiki names no plugin to download, so an offline ``wiki config``
    warns of none.
    """
    shutil.rmtree(root, ignore_errors=True)
    planted = _wiki(
        tmp_path,
        'init',
        '--path',
        str(root),
        env={WIKI_FREEZE_TIME: _INSTANT},
    )
    assert planted.returncode == 0
    shutil.rmtree(root / '.wiki' / 'obsidian' / 'plugins')
    frontmatter = (
        'name: page\ntitle: Page\ndesc: A page.\ntags: []\nsources: []\n'
        f'created: {_INSTANT}\nupdated: {_INSTANT}\n'
    )
    page = f'---\n{frontmatter}---\n\n# Page\n\nSee [[nosuch]].\n'
    (root / 'page.md').write_text(page, encoding='utf-8')


def _stdout_that_refuses(
    tmp_path: pathlib.Path,
    target: str,
) -> tuple[Optional[int], int]:
    """Open a descriptor that refuses a write, to hand a run as stdout.

    ``target`` names the refusal: ``read-only``, a file open for reading;
    ``full-pipe``, a non-blocking pipe full to the last byte, whose read
    end is returned first, to hold it open; ``full-device``,
    ``/dev/full``. The caller closes both descriptors.
    """
    if target == 'read-only':
        (tmp_path / 'out').touch()
        return None, os.open(tmp_path / 'out', os.O_RDONLY)
    if target == 'full-pipe':
        # a pipe stays open at its read end and full to the last byte, so its
        # first write would block
        held, stdout = os.pipe()
        os.set_blocking(stdout, False)
        for size in (4096, 1):
            try:
                while True:
                    os.write(stdout, b'x' * size)
            except BlockingIOError:
                pass
        return held, stdout
    return None, os.open('/dev/full', os.O_WRONLY)
