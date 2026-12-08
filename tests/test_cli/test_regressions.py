"""Regression tests pinning ``wiki`` CLI behaviors."""

from __future__ import annotations

import errno
import os
import pathlib
import subprocess

import pytest

from tests._helpers import WIKI, _env

from .conftest import _needs_wiki, _wiki

__all__ = [
    'test_not_found_message_is_clean',
    'test_broken_pipe_is_quiet',
    'test_stdout_that_cannot_take_the_output_fails_on_one_line',
    'test_error_with_stdout_closed_fails_on_one_line',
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
    held = None
    if target == 'read-only':
        (tmp_path / 'out').touch()
        stdout = os.open(tmp_path / 'out', os.O_RDONLY)
    elif target == 'full-pipe':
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
    else:
        stdout = os.open('/dev/full', os.O_WRONLY)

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
