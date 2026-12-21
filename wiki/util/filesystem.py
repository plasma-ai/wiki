"""Functions for saving and loading on the file system.

Can be accessed via alias ``wiki.util.fs``.
"""

from __future__ import annotations

import errno
import os
import pathlib
import secrets
import stat
import tempfile
import typing
from typing import Optional, Union

from wiki.exceptions import _NotRegularFileError, _SymlinkError
from wiki.util.str import diagnostic

__all__ = []

# the characters a temp name adds to the file's own: two dots and the eight of
# its random part
_TEMP_NAME_EXTRA = 10

#: the device, inode and change time of a link the run may replace
LinkIdentity = tuple[int, int, int]


def write_atomic(path: pathlib.Path, text: Union[str, bytes]) -> None:
    """Write ``text`` to ``path`` atomically (temp file + rename).

    A plain ``write_text`` truncates before writing, exposing an empty or
    partial file to concurrent readers and leaving a torn file if the
    process dies mid-write. Staging to a temp file in the same directory
    and ``os.replace``-ing it into place makes every read all-or-nothing.
    The dot-prefixed temp name keeps a leftover from a crash out of the
    wiki walk. Bytes are written as given, for a file that is not UTF-8.
    """
    # every temp file is named before it is made, so an interrupt landing as
    # its create returns still finds it to discard
    staged: list[pathlib.Path] = []
    try:
        fd, mode = create_temp(path, staged)
        tmp = staged[-1]
        _write(fd, text)
        replace_temp(tmp, path, mode, staged)
    except BaseException:
        # discard every temp file made, leaving the target untouched
        for name in staged:
            name.unlink(missing_ok=True)
        raise


def broken_link(path: pathlib.Path) -> Optional[LinkIdentity]:
    """Return the identity of a symlink at ``path`` only if already dangling."""
    try:
        entry = path.lstat()
        if stat.S_ISLNK(entry.st_mode):
            try:
                os.stat(path)
            except FileNotFoundError:
                return entry.st_dev, entry.st_ino, entry.st_ctime_ns
    except OSError:
        pass
    return None


def can_seed(path: pathlib.Path, link: Optional[LinkIdentity]) -> bool:
    """Return whether a vacant name or a broken link still stands as probed."""
    if link is None:
        return not os.path.lexists(path)
    return broken_link(path) == link


def write_new(
    path: pathlib.Path,
    text: Union[str, bytes],
    *,
    link: Optional[LinkIdentity] = None,
) -> None:
    """Write ``text`` to a vacant name or over the broken ``link`` the caller saw.

    The text is staged as :func:`write_atomic` stages a new file, then
    hard-linked to ``path``: the link fails when any entry holds the name,
    a dangling symlink among them, so a file another writer puts there
    after the caller looked is never replaced. Where the file system makes
    no hard link, the name is checked again just before the rename, which
    narrows that window but cannot close it. Replacing a broken link
    needs the same last check, of both the link and its target.

    Raises:
        FileExistsError: If an entry holds ``path``.

    """
    staged: list[pathlib.Path] = []
    try:
        fd = _create(path, 0o666, staged)
        tmp = staged[-1]
        _write(fd, text)
        if link is not None:
            if not can_seed(path, link):
                message = os.strerror(errno.EEXIST)
                raise FileExistsError(errno.EEXIST, message, str(path))
            os.replace(tmp, path)
            return
        try:
            os.link(tmp, path)
        except FileExistsError:
            raise
        except OSError:
            # no hard link on this file system, or a failure the rename
            # reports too: check the name again just before the rename
            if os.path.lexists(path):
                message = os.strerror(errno.EEXIST)
                raise FileExistsError(errno.EEXIST, message, str(path)) from None
            os.replace(tmp, path)
    finally:
        # discard the temp name, linked into place or not
        for name in staged:
            name.unlink(missing_ok=True)


def create_temp(path: pathlib.Path, staged: list[pathlib.Path]) -> tuple[int, int]:
    """Create the dot-named temp file of a write to ``path``.

    A file that is there keeps its own mode, so its temp file is made
    0600 and shows no other user the new text first; a new file's temp
    file is an ordinary create under 0666, which takes the mode the
    kernel gives a new file (the umask, or a folder's default ACL), and
    keeps it. The temp file's name is appended to ``staged`` before its
    create, so a caller that discards every name there on the way out
    leaves none behind, whenever an interrupt lands.

    Returns:
        The temp file's descriptor and the mode it was made under.

    """
    mode = 0o600 if os.path.exists(path) else 0o666
    return _create(path, mode, staged), mode


def replace_temp(
    tmp: pathlib.Path,
    path: pathlib.Path,
    mode: int,
    staged: list[pathlib.Path],
) -> None:
    """Put ``tmp``, made by :func:`create_temp` under ``mode``, in ``path``'s place.

    ``os.replace`` carries the temp file's mode onto the target, so the
    temp file first takes the mode the target has. A target gone since
    :func:`create_temp` looked takes the mode a create gives a new file,
    read off a probe made beside it and named in ``staged`` too.
    """
    try:
        os.chmod(tmp, path.stat().st_mode & 0o777)
    except FileNotFoundError:
        if mode != 0o666:
            os.close(_create(path, 0o666, staged))
            probe = staged[-1]
            os.chmod(tmp, probe.stat().st_mode & 0o777)
            probe.unlink()
    os.replace(tmp, path)


def open_regular(path: pathlib.Path, *, follow: bool = True) -> int:
    """Open ``path`` for reading and return its descriptor, if a regular file.

    A read of a FIFO waits for a writer, and its open waits too unless it
    is non-blocking, so the open is ``O_NONBLOCK`` and the file is judged
    on the open descriptor, which no swap of the name can change; a
    regular file's descriptor is then made blocking again for the read.
    Unless ``follow``, the open follows no symlink at ``path``
    (``O_NOFOLLOW``).

    Raises:
        _NotRegularFileError: If ``path`` is not a regular file, such as a
            FIFO, a folder or a socket.
        _SymlinkError: If ``path`` is a symlink and ``follow`` is false.

    """
    flags = os.O_RDONLY | os.O_NONBLOCK
    if not follow:
        flags |= os.O_NOFOLLOW
    try:
        fd = os.open(path, flags)
    except OSError as e:
        # a socket is never opened: its open fails, with ENXIO on Linux and
        # EOPNOTSUPP on macOS
        if e.errno in (errno.ENXIO, errno.EOPNOTSUPP):
            raise _NotRegularFileError(path=path) from None
        # O_NOFOLLOW fails a symlink with ELOOP, as a loop in the folders
        # above it fails
        if (not follow) and (e.errno == errno.ELOOP) and os.path.islink(path):
            raise _SymlinkError(path=path) from None
        raise
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise _NotRegularFileError(path=path)
        os.set_blocking(fd, True)
    except BaseException:
        os.close(fd)
        raise
    return fd


@typing.overload
def read_regular(
    path: pathlib.Path,
    *,
    encoding: None = None,
    follow: bool = True,
) -> bytes: ...


@typing.overload
def read_regular(path: pathlib.Path, *, encoding: str, follow: bool = True) -> str: ...


def read_regular(
    path: pathlib.Path,
    *,
    encoding: Optional[str] = None,
    follow: bool = True,
) -> Union[str, bytes]:
    r"""Return the contents of ``path``, if a regular file (:func:`open_regular`).

    The contents are bytes when no ``encoding`` is given, else text read
    with universal newlines, so a ``\r\n`` or a lone ``\r`` reads as ``\n``.
    Unless ``follow``, a symlink at ``path`` is refused, never read.

    Raises:
        _NotRegularFileError: If ``path`` is not a regular file, such as a
            FIFO, a folder or a socket.
        _SymlinkError: If ``path`` is a symlink and ``follow`` is false.

    """
    mode = 'rb' if encoding is None else 'r'
    with os.fdopen(
        open_regular(path, follow=follow), mode, encoding=encoding
    ) as handle:
        return handle.read()


# ------ helper functions


def _create(path: pathlib.Path, mode: int, staged: list[pathlib.Path]) -> int:
    """Create a dot-named temp file beside ``path`` and return its descriptor.

    The file is made under ``mode``, less the umask or as a folder's
    default ACL sets it. Its random name is appended to ``staged`` before
    the create, so the caller can discard a file whose create an interrupt
    cut short; a name another file holds is taken back out and redrawn.
    A name the file system finds too long is drawn once more from the
    file's name with as many characters cut as the dots and the random
    characters add, so a file whose own name fits its folder is written
    however near the limit that name is, whether the file system counts
    a name in bytes or in characters.
    """
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, 'O_BINARY', 0)
    name = path.name
    for _ in range(tempfile.TMP_MAX):
        staged.append(path.parent / f'.{name}.{secrets.token_hex(4)}')
        try:
            return os.open(staged[-1], flags, mode)
        except FileExistsError:
            staged.pop()
        except OSError as e:
            cut = len(path.name) - _TEMP_NAME_EXTRA
            if (e.errno != errno.ENAMETOOLONG) or (name != path.name) or (cut < 0):
                raise
            staged.pop()
            name = path.name[:cut]
    raise FileExistsError(errno.EEXIST, 'No usable temporary file name found')


def _not_regular_error(shown: str) -> ValueError:
    """Build the not-a-regular-file error, naming the file as ``shown``."""
    return ValueError(f'Cannot read {diagnostic(shown)} (not a regular file).')


def _write(fd: int, text: Union[str, bytes]) -> None:
    """Write ``text`` to the open temp file ``fd`` and close it."""
    if isinstance(text, bytes):
        with os.fdopen(fd, 'wb') as handle:
            handle.write(text)
    else:
        # newline='\n' writes LF verbatim on every platform, so a rewrite
        # normalizes CRLF and never reintroduces it
        with os.fdopen(fd, 'w', encoding='utf-8', newline='\n') as handle:
            handle.write(text)
