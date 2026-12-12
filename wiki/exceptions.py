"""Exceptions for ``wiki``."""

from __future__ import annotations

import functools
import pathlib
from typing import Any

__all__ = ['PageDecodeError']


class PageDecodeError(UnicodeDecodeError):
    """A file of the wiki holds bytes that are not valid UTF-8.

    Reads as the file's path, the offset of its first invalid byte and
    the remedy, where the base class reads as the codec's own sentence.
    It stays a ``UnicodeDecodeError``, so a handler for one catches it.
    """

    #: the file's path, relative to the wiki root
    path: str

    def __init__(
        self: PageDecodeError,
        encoding: str,
        object: bytes,
        start: int,
        end: int,
        reason: str,
        /,
        *,
        path: str,
    ) -> None:
        """Bind the codec's arguments and the file's ``path``."""
        super().__init__(encoding, object, start, end, reason)
        self.path = path

    def __reduce__(
        self: PageDecodeError,
    ) -> tuple[functools.partial[PageDecodeError], tuple[Any, ...]]:
        """Rebuild the error with its ``path``, so it crosses a process boundary."""
        return functools.partial(type(self), path=self.path), self.args

    def __str__(self: PageDecodeError) -> str:
        """Return the error line: the path, the byte and the remedy."""
        return f'{self.path}: {_invalid_utf8(self)}; re-save the file as UTF-8'


# ------ helper classes


class _NotRegularFileError(OSError):
    """A file opened for reading is not a regular file, such as a FIFO.

    Its ``path`` names the file, for a caller that shows it its own way.
    """

    #: the file opened for reading
    path: pathlib.Path

    def __init__(self: _NotRegularFileError, *, path: pathlib.Path) -> None:
        """Bind the file's ``path`` and name it in the message."""
        super().__init__(f'Not a regular file: {path}')
        self.path = path


class _SymlinkError(OSError):
    """A file opened for reading with no link followed is a symlink.

    Its ``path`` names the link, for a caller that shows it its own way.
    """

    #: the link opened for reading
    path: pathlib.Path

    def __init__(self: _SymlinkError, *, path: pathlib.Path) -> None:
        """Bind the link's ``path`` and name it in the message."""
        super().__init__(f'A symlink: {path}')
        self.path = path


class _PluginChecksumError(ValueError):
    """A downloaded plugin asset failed its pinned-digest check."""


class _Terminated(BaseException):
    """Raised by the handler of ``guard_stop_signals`` when a stop signal arrives.

    Its ``signum`` names the signal, which ends the process once the run
    has unwound.
    """

    #: the signal that arrived
    signum: int

    def __init__(self: _Terminated, signum: int) -> None:
        """Bind the signal's number."""
        super().__init__(signum)
        self.signum = signum


# ------ helper functions


def _invalid_utf8(e: UnicodeDecodeError) -> str:
    """Return the phrase for undecodable bytes, giving the first invalid byte."""
    return f'not valid UTF-8 at byte {e.start}'
