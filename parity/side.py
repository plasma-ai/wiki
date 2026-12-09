"""Functions for running one side under a built environment."""

from __future__ import annotations

import dataclasses
import json
import os
import pathlib
import shutil
import subprocess
import tempfile
from collections.abc import Iterable, Mapping, Sequence

from . import cache
from .cache import Names

__all__ = []

#: the stderr line an engine prints first when ``WIKI_FREEZE_TIME`` is set
NOTICE = b'WIKI_FREEZE_TIME is set: timestamps use its fixed instant, not the clock.\n'
#: the variable that names the file a side appends its identity record to
TRACE = 'WIKI_TRACE'
#: what a stdout that is a side's version line, and nothing else, is compared as
VERSION = b'<version>\n'
#: seconds one command may run -- a side that runs this long has hung
TIMEOUT = 3_600

# the locale and zone every side runs under: a UTF-8 locale that macOS and
# Linux both ship, and a POSIX zone string that needs no zone files and sits
# off UTC by an odd offset, so a stamp taken in local time shows
_LANG = 'C.UTF-8'
_TZ = '<+0545>-05:45'
# the folders after git's own on every side's PATH
_SYSTEM_PATH = ('/usr/bin', '/bin', '/usr/sbin', '/sbin')


@dataclasses.dataclass(frozen=True)
class Side:
    """One engine under comparison.

    Attributes:
        name: Label of the side in results.
        argv: Command prefix; the harness appends the wiki arguments.
        env: Variables set for this side only, over the fixed environment.
        describe: A whole command whose stdout says what the side is made
            of (its interpreter, its dependencies, its commit), for the
            result file. Empty for a side that has none.
        notice: Whether the side prints :data:`NOTICE` when
            ``WIKI_FREEZE_TIME`` is set. A side that fixes its clock through
            a wrapper prints none.
        identity: The identity record the side must write on every command
            (its engine, its version and its build id). Empty for a side
            that writes none.
        judge: A whole command that answers what the side's interpreter
            makes of an input, for the classifiers of the registry. Empty
            for a side that has none.
        tap: A whole command that takes a wiki root, runs ``lint`` and
            ``update`` there inside the side's interpreter, and prints the
            kinds they met, for the perturbation. Empty for a side that
            has none.
        points: A whole command that prints what the side's interpreter
            makes of every code point, for the interpreters run. Empty for a
            side that has none.
        caches: The names of the two cache files the side keeps: v1's
            unless the side declares its own.

    """

    name: str
    argv: tuple[str, ...]
    env: Mapping[str, str] = dataclasses.field(default_factory=dict)
    describe: tuple[str, ...] = ()
    notice: bool = True
    identity: Mapping[str, str] = dataclasses.field(default_factory=dict)
    judge: tuple[str, ...] = ()
    tap: tuple[str, ...] = ()
    points: tuple[str, ...] = ()
    caches: Names = dataclasses.field(default_factory=Names)


@dataclasses.dataclass(frozen=True)
class Raw:
    """What one command printed and returned, as its process left it.

    Attributes:
        stdout: The bytes written to stdout.
        stderr: The bytes written to stderr, the notice line among them.
        code: The exit code.
        identity: Whether the command wrote the side's identity record, and
            nothing else, on a side that has one; always true on a side
            that has none.

    """

    stdout: bytes
    stderr: bytes
    code: int
    identity: bool = True


@dataclasses.dataclass(frozen=True)
class Outcome:
    """What one command printed and returned.

    Attributes:
        stdout: The bytes written to stdout.
        stderr: The bytes written to stderr, without the notice line, and
            with each cache file of the side named as v1 names it where it
            is printed below the cache folder of a wiki the command ran on.
        code: The exit code.
        notice: Whether the side kept the notice rule: stderr opened with
            the notice on a command that reads the clock, and without it
            on a command that does not. Always true on a side that prints
            none.
        identity: Whether the command wrote the side's identity record, and
            nothing else, on a side that has one; always true on a side
            that has none.

    """

    stdout: bytes
    stderr: bytes
    code: int
    notice: bool = True
    identity: bool = True


def environment(side: Side, home: pathlib.Path, *, now: str) -> dict[str, str]:
    """Return the full environment of ``side``; nothing else is inherited.

    Args:
        side: The side to run.
        home: Scratch home folder; it holds the global git config.
        now: RFC 3339 instant for ``WIKI_FREEZE_TIME``.

    Returns:
        The variables to run every command of the side under.

    """
    # git first, so both sides call the git the harness resolved
    folders: list[str] = list(_SYSTEM_PATH)
    git = shutil.which('git')
    if git and (os.path.dirname(git) not in folders):
        folders.insert(0, os.path.dirname(git))
    gitconfig = home / '.gitconfig'
    config_dir = home / 'wiki_config'
    # NOTE: the Python engine drops GIT_CONFIG_GLOBAL and GIT_CONFIG_NOSYSTEM
    #   from its git children, which then read the same file as $HOME/.gitconfig
    #   and still read the system config
    env = {
        'PATH': os.pathsep.join(folders),
        'HOME': f'{home}',
        'WIKI_CONFIG_DIR': f'{config_dir}',
        'OFFLINE_MODE': 'true',
        'GIT_CONFIG_GLOBAL': f'{gitconfig}',
        'GIT_CONFIG_NOSYSTEM': '1',
        'LANG': _LANG,
        'TZ': _TZ,
        'WIKI_FREEZE_TIME': now,
    }
    env.update(side.env)
    return env


def run(
    side: Side,
    args: Sequence[str],
    *,
    cwd: pathlib.Path,
    env: Mapping[str, str],
    notice: bool = True,
    roots: Iterable[pathlib.Path] = (),
) -> Outcome:
    """Run one wiki command on ``side`` and capture it.

    Args:
        side: The side to run.
        args: Wiki arguments, appended to the side's prefix.
        cwd: Working directory of the command.
        env: Full environment, from :func:`environment`.
        notice: Whether the command reads the clock, so that a side which
            prints the notice prints it here.
        roots: The roots of the wikis the command runs on, below whose
            cache folders stderr names the side's cache files as v1 names
            them (:func:`parity.cache.printed`).

    Returns:
        The streams and the exit code, with the notice line removed from
        the head of stderr where the side owes it and the side's cache
        files named as v1's, and whether the side proved its identity.

    """
    ran = raw(side, args, cwd=cwd, env=env)
    return outcome(side, ran, notice=notice, roots=roots)


def raw(
    side: Side,
    args: Sequence[str],
    *,
    cwd: pathlib.Path,
    env: Mapping[str, str],
) -> Raw:
    """Run one wiki command on ``side`` and return what its process left.

    Args:
        side: The side to run.
        args: Wiki arguments, appended to the side's prefix.
        cwd: Working directory of the command.
        env: Full environment, from :func:`environment`.

    Returns:
        The streams as the command wrote them and the exit code, and
        whether the side proved its identity.

    """
    identity = True
    if side.identity:
        # a fresh file outside the tree, so the record is this command's alone
        with tempfile.TemporaryDirectory() as folder:
            trace = pathlib.Path(folder) / 'trace'
            result = _spawn(side, args, cwd=cwd, env={**env, TRACE: f'{trace}'})
            identity = _identified(trace, side.identity)
    else:
        result = _spawn(side, args, cwd=cwd, env=env)
    return Raw(
        stdout=result.stdout,
        stderr=result.stderr,
        code=result.returncode,
        identity=identity,
    )


def outcome(
    side: Side,
    ran: Raw,
    *,
    notice: bool = True,
    roots: Iterable[pathlib.Path] = (),
) -> Outcome:
    """Return what a command of ``side`` left, as the sides are compared on it.

    Args:
        side: The side that ran the command.
        ran: What its process left, from :func:`raw`.
        notice: Whether the command reads the clock, so that a side which
            prints the notice prints it here.
        roots: The roots of the wikis the command ran on, below whose
            cache folders stderr names the side's cache files as v1 names
            them (:func:`parity.cache.printed`).

    Returns:
        The streams and the exit code, with the notice line removed from
        the head of stderr where the side owes it and the side's cache
        files named as v1's, and whether the side proved its identity.

    """
    stderr = ran.stderr
    kept = True
    if side.notice:
        kept = stderr.startswith(NOTICE) == notice
        if kept and notice:
            stderr = stderr[len(NOTICE) :]
    stderr = cache.printed(stderr, side.caches, roots)
    return Outcome(
        stdout=ran.stdout,
        stderr=stderr,
        code=ran.code,
        notice=kept,
        identity=ran.identity,
    )


def shown(stdout: bytes, version: str) -> bytes:
    """Return ``stdout`` as the sides are compared on it.

    A stdout that is the side's version line, and nothing else, reads as
    :data:`VERSION`, so two engines whose versions differ agree on it.

    Args:
        stdout: What the side printed.
        version: The version the side states; empty for none, where every
            stdout is compared as printed.

    """
    if version and (stdout == f'{version}\n'.encode()):
        return VERSION
    return stdout


# ------ helper functions


def _spawn(
    side: Side,
    args: Sequence[str],
    *,
    cwd: pathlib.Path,
    env: Mapping[str, str],
) -> subprocess.CompletedProcess[bytes]:
    """Run one wiki command on ``side`` to its end."""
    return subprocess.run(
        [*side.argv, *args],
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=TIMEOUT,
    )


def _identified(trace: pathlib.Path, expected: Mapping[str, str]) -> bool:
    """Return whether ``trace`` holds the record ``expected``, and no other."""
    if not trace.is_file():
        return False
    try:
        records = [json.loads(line) for line in trace.read_bytes().splitlines()]
    except ValueError:
        return False
    return records == [dict(expected)]
