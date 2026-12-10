"""Functions for saving and loading on the file system.

Can be accessed via alias ``wiki.util.fs``.
"""

from __future__ import annotations

import errno
import os
import pathlib
import secrets
import tempfile
from typing import Union

__all__ = []


def write_atomic(path: pathlib.Path, text: Union[str, bytes]) -> None:
    """Write ``text`` to ``path`` atomically (temp file + rename).

    A plain ``write_text`` truncates before writing, exposing an empty or
    partial file to concurrent readers and leaving a torn file if the
    process dies mid-write. Staging to a temp file in the same directory
    and ``os.replace``-ing it into place makes every read all-or-nothing.
    The dot-prefixed temp name keeps a leftover from a crash out of the
    wiki walk. Bytes are written as given, for a file that is not UTF-8.
    """
    # a file that is there keeps its own mode, so its temp file is made 0600
    # and shows no other user the new text first; a new file's temp file is an
    # ordinary create under 0666, which takes the mode the kernel gives a new
    # file (the umask, or a folder's default ACL) and keeps it
    mode = 0o600 if os.path.exists(path) else 0o666
    # every temp file is named before it is made, so an interrupt landing as
    # its create returns still finds it to discard
    staged: list[pathlib.Path] = []
    try:
        fd = _create(path, mode, staged)
        tmp = staged[-1]
        if isinstance(text, bytes):
            with os.fdopen(fd, 'wb') as handle:
                handle.write(text)
        else:
            # newline='\n' writes LF verbatim on every platform, so a rewrite
            # normalizes CRLF and never reintroduces it
            with os.fdopen(fd, 'w', encoding='utf-8', newline='\n') as handle:
                handle.write(text)
        # os.replace carries the temp file's mode onto the target: preserve
        # the existing mode; a target gone since the first look takes the
        # mode a create gives a new file, read off a probe made beside it
        try:
            os.chmod(tmp, path.stat().st_mode & 0o777)
        except FileNotFoundError:
            if mode != 0o666:
                os.close(_create(path, 0o666, staged))
                probe = staged[-1]
                os.chmod(tmp, probe.stat().st_mode & 0o777)
                probe.unlink()
        os.replace(tmp, path)
    except BaseException:
        # discard every temp file made, leaving the target untouched
        for name in staged:
            name.unlink(missing_ok=True)
        raise


# ------ helper functions


def _create(path: pathlib.Path, mode: int, staged: list[pathlib.Path]) -> int:
    """Create a dot-named temp file beside ``path`` and return its descriptor.

    The file is made under ``mode``, less the umask or as a folder's
    default ACL sets it. Its random name is appended to ``staged`` before
    the create, so the caller can discard a file whose create an interrupt
    cut short; a name another file holds is taken back out and redrawn.
    """
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, 'O_BINARY', 0)
    for _ in range(tempfile.TMP_MAX):
        staged.append(path.parent / f'.{path.name}.{secrets.token_hex(4)}')
        try:
            return os.open(staged[-1], flags, mode)
        except FileExistsError:
            staged.pop()
    raise FileExistsError(errno.EEXIST, 'No usable temporary file name found')
