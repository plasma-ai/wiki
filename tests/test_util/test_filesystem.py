"""Test the ``wiki.util.filesystem`` module."""

from __future__ import annotations

import contextlib
import errno
import os
import pathlib
import shutil
import socket
import stat
import subprocess
import sys
from typing import Any

import pytest

from wiki import exceptions
from wiki.util import filesystem
from wiki.util.filesystem import open_regular, write_atomic, write_new

__all__ = [
    'test_write_atomic_writes_lf_bytes',
    'test_write_atomic_writes_bytes_as_given',
    'test_write_atomic_preserves_mode',
    'test_write_atomic_gives_a_new_file_the_create_mode_and_keeps_an_old_ones',
    'test_write_atomic_new_file_takes_a_default_acl',
    'test_write_atomic_failure_discards_temp',
    'test_write_atomic_unencodable_discards_temp',
    'test_write_atomic_interrupt_discards_temp',
    'test_write_atomic_redraws_a_taken_temp_name',
    'test_write_atomic_writes_a_name_as_long_as_the_limit',
    'test_write_new_never_replaces_a_taken_name',
    'test_open_regular_refuses_a_file_that_is_not_regular',
    'test_read_regular_refuses_a_symlink_unless_it_follows',
]

# the umask the mode tests write under
_UMASK = 0o027
# the longest name a folder takes: 255 characters on macOS, 255 bytes elsewhere
_NAME_MAX = 255


def test_write_atomic_writes_lf_bytes(tmp_path: pathlib.Path) -> None:
    """Written text lands byte-exact, with LF line endings on every platform."""
    target = tmp_path / 'page.md'
    write_atomic(target, 'alpha\nbeta\n')
    assert target.read_bytes() == b'alpha\nbeta\n'


def test_write_atomic_writes_bytes_as_given(tmp_path: pathlib.Path) -> None:
    """Bytes land as given, so a file that is not UTF-8 keeps its encoding."""
    target = tmp_path / '.gitattributes'
    latin1 = '# café\r\n*.png binary\r\n'.encode('latin-1')
    write_atomic(target, latin1)
    assert target.read_bytes() == latin1


def test_write_atomic_preserves_mode(tmp_path: pathlib.Path) -> None:
    """A rewrite keeps the target's permission bits."""
    target = tmp_path / 'page.md'
    write_atomic(target, 'first\n')
    os.chmod(target, 0o600)
    write_atomic(target, 'second\n')
    assert target.read_text(encoding='utf-8') == 'second\n'
    assert target.stat().st_mode & 0o777 == 0o600


@pytest.mark.parametrize(
    argnames=('case', 'mode'),
    argvalues=[
        ('new', 0o666 & ~_UMASK),
        ('kept', 0o600),
        ('gone-after-the-first-look', 0o666 & ~_UMASK),
    ],
    ids=['new', 'kept', 'gone-after-the-first-look'],
)
def test_write_atomic_gives_a_new_file_the_create_mode_and_keeps_an_old_ones(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    case: str,
    mode: int,
) -> None:
    """A new file takes the mode a create gives it; a file there keeps its own.

    A file deleted between the first look and the swap takes a new
    file's mode too, not the 0600 its temp file was made under.
    """
    target = tmp_path / 'page.md'
    if case != 'new':
        target.write_text('first\n', encoding='utf-8')
        os.chmod(target, 0o600)
    if case == 'gone-after-the-first-look':
        _delete_as_written(monkeypatch, target)
    umask = os.umask(_UMASK)
    try:
        write_atomic(target, 'second\n')
    finally:
        os.umask(umask)
    assert target.read_text(encoding='utf-8') == 'second\n'
    assert stat.S_IMODE(target.stat().st_mode) == mode
    assert list(tmp_path.iterdir()) == [target]


@pytest.mark.skipif(
    (sys.platform != 'linux') or (shutil.which('setfacl') is None),
    reason='a default ACL needs Linux and setfacl',
)
@pytest.mark.parametrize('case', ['new', 'gone-after-the-first-look'])
def test_write_atomic_new_file_takes_a_default_acl(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    case: str,
) -> None:
    """A new file in a folder with a default ACL takes the ACL's mode.

    The kernel sets a new file's mode from the folder's default ACL in
    place of the umask, and the write keeps that mode, for a file deleted
    between the first look and the swap too.
    """
    folder = tmp_path / 'notes'
    folder.mkdir()
    _set_default_acl(folder, 'u::rwx,g::rwx,o::---')
    target = folder / '_index.md'
    if case == 'gone-after-the-first-look':
        target.write_text('first\n', encoding='utf-8')
        _delete_as_written(monkeypatch, target)
    umask = os.umask(0o022)
    try:
        write_atomic(target, 'text\n')
    finally:
        os.umask(umask)
    assert stat.S_IMODE(target.stat().st_mode) == 0o660


def test_write_atomic_failure_discards_temp(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A failed swap keeps the old contents and leaves no temp file behind.

    The staging temp is dot-prefixed, so even mid-write it never shows
    up in a directory walk of the wiki tree.
    """
    target = tmp_path / 'page.md'
    write_atomic(target, 'original\n')

    # fail the swap after the temp file is fully staged
    staged = []

    def refuse(src: pathlib.Path, dst: pathlib.Path) -> None:
        """Record the staged temp name and fail as if the disk refused."""
        staged.append(src.name)
        raise OSError('replace refused')

    monkeypatch.setattr(os, 'replace', refuse)
    with pytest.raises(OSError, match='replace refused'):
        write_atomic(target, 'updated\n')
    # the staged temp was dot-prefixed and is discarded; the target survives
    assert staged[0].startswith('.page.md.')
    assert target.read_text(encoding='utf-8') == 'original\n'
    assert list(tmp_path.iterdir()) == [target]


def test_write_atomic_unencodable_discards_temp(tmp_path: pathlib.Path) -> None:
    """A failure while writing the temp file leaves nothing behind.

    Unencodable text raises before the swap, so the temp file is
    discarded and no target is created.
    """
    target = tmp_path / 'page.md'
    with pytest.raises(UnicodeEncodeError):
        write_atomic(target, 'lone surrogate \ud800\n')
    assert list(tmp_path.iterdir()) == []


@pytest.mark.parametrize(
    argnames=('step', 'existing'),
    argvalues=[
        ('create', False),
        ('create', True),
        ('replace', False),
        ('replace', True),
    ],
    ids=['create-new', 'create-existing', 'replace-new', 'replace-existing'],
)
def test_write_atomic_interrupt_discards_temp(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    step: str,
    existing: bool,
) -> None:
    """An interrupt at any step of a write leaves no temp file behind.

    A signal can land as the temp file's create returns, before the
    write holds its descriptor, or just before the temp file takes the
    target's place; either way the temp file is discarded and the target
    keeps its old contents.
    """
    target = tmp_path / 'page.md'
    if existing:
        write_atomic(target, 'original\n')
    real = os.open

    def interrupted(*args: Any, **kwargs: Any) -> Any:
        """Raise as a Ctrl-C would, after the create or before the swap."""
        if step == 'create':
            real(*args, **kwargs)
        raise KeyboardInterrupt

    with monkeypatch.context() as patch:
        patch.setattr(os, 'open' if step == 'create' else 'replace', interrupted)
        with pytest.raises(KeyboardInterrupt):
            write_atomic(target, 'updated\n')
    if existing:
        assert target.read_text(encoding='utf-8') == 'original\n'
        assert list(tmp_path.iterdir()) == [target]
    else:
        assert list(tmp_path.iterdir()) == []


@pytest.mark.parametrize(
    argnames='free', argvalues=[True, False], ids=['free', 'none-free']
)
def test_write_atomic_redraws_a_taken_temp_name(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    free: bool,
) -> None:
    """A temp name another file holds is redrawn, and never discarded.

    The other file is left as it was. A write that finds every name it
    draws taken fails, and leaves the target untouched.
    """
    target = tmp_path / 'page.md'
    taken = tmp_path / '.page.md.taken'
    taken.write_text('another file\n', encoding='utf-8')
    draws = iter(['taken', 'fresh'] if free else ['taken'] * 3)
    monkeypatch.setattr(filesystem.secrets, 'token_hex', lambda size: next(draws))
    monkeypatch.setattr(filesystem.tempfile, 'TMP_MAX', 3)
    if free:
        write_atomic(target, 'text\n')
        assert target.read_text(encoding='utf-8') == 'text\n'
    else:
        with pytest.raises(FileExistsError):
            write_atomic(target, 'text\n')
        assert not target.exists()
    assert taken.read_text(encoding='utf-8') == 'another file\n'
    assert sorted(path.name for path in tmp_path.iterdir()) == sorted(
        ['.page.md.taken', *(['page.md'] if free else [])]
    )


@pytest.mark.parametrize('character', ['x', '\u8a9e'], ids=['one-byte', 'three-bytes'])
def test_write_atomic_writes_a_name_as_long_as_the_limit(
    tmp_path: pathlib.Path,
    character: str,
) -> None:
    """A file whose name is as long as a folder takes is written new and over itself.

    Its temp name would be longer than the limit, so it is cut, for the
    temp file alone, by whole characters: the name is written whether
    the file system counts it in bytes or in characters, and no temp
    file is left.
    """
    width = 1 if sys.platform == 'darwin' else len(character.encode('utf-8'))
    name = character * ((_NAME_MAX - 3) // width) + '.md'
    target = tmp_path / name

    write_atomic(target, 'first\n')
    write_atomic(target, 'second\n')
    assert target.read_text(encoding='utf-8') == 'second\n'
    target.unlink()
    write_new(target, 'third\n')
    assert target.read_text(encoding='utf-8') == 'third\n'
    assert list(tmp_path.iterdir()) == [target]


@pytest.mark.parametrize('entry', ['none', 'file', 'dangling-link'])
@pytest.mark.parametrize(
    argnames='links',
    argvalues=[True, False],
    ids=['hard-links', 'no-hard-links'],
)
def test_write_new_never_replaces_a_taken_name(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    entry: str,
    links: bool,
) -> None:
    """A new file lands under a new file's mode, and a taken name is refused.

    Any entry at the name refuses the write, a dangling link among them,
    and is left as it was, whether or not the file system makes hard
    links. No temp file is left either way.
    """
    target = tmp_path / '_index.md'
    if entry == 'file':
        target.write_text('another writer\n', encoding='utf-8')
    elif entry == 'dangling-link':
        target.symlink_to(tmp_path / 'missing')
    if not links:

        def link(*args: Any, **kwargs: Any) -> None:
            """Fail as a file system without hard links fails."""
            raise OSError(errno.EPERM, os.strerror(errno.EPERM))

        monkeypatch.setattr(os, 'link', link)
    umask = os.umask(_UMASK)
    try:
        if entry == 'none':
            write_new(target, 'text\n')
        else:
            with pytest.raises(FileExistsError):
                write_new(target, 'text\n')
    finally:
        os.umask(umask)
    if entry == 'none':
        assert target.read_text(encoding='utf-8') == 'text\n'
        assert stat.S_IMODE(target.stat().st_mode) == 0o666 & ~_UMASK
        assert target.stat().st_nlink == 1
    elif entry == 'file':
        assert target.read_text(encoding='utf-8') == 'another writer\n'
    else:
        assert target.readlink() == tmp_path / 'missing'
    assert list(tmp_path.iterdir()) == [target]


@pytest.mark.parametrize('kind', ['fifo', 'folder', 'socket'])
def test_open_regular_refuses_a_file_that_is_not_regular(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    kind: str,
) -> None:
    """A FIFO, a folder or a socket is refused with one error that names it.

    A FIFO and a folder open and are judged on the descriptor; a socket
    never opens, and its failed open is refused the same way.
    """
    target = tmp_path / '_index.md'
    with contextlib.ExitStack() as stack:
        if kind == 'fifo':
            os.mkfifo(target)
        elif kind == 'folder':
            target.mkdir()
        else:
            # a socket's name has a short length limit, so it is bound from
            # its own folder
            monkeypatch.chdir(tmp_path)
            listener = stack.enter_context(socket.socket(socket.AF_UNIX))
            listener.bind(target.name)
        with pytest.raises(exceptions._NotRegularFileError) as caught:
            open_regular(target)
    assert caught.value.path == target


@pytest.mark.parametrize('reached', ['file', 'missing'])
def test_read_regular_refuses_a_symlink_unless_it_follows(
    tmp_path: pathlib.Path,
    reached: str,
) -> None:
    """A read that follows no link refuses a symlink, naming it, and reads nothing.

    A read that follows links reads the file the link reaches, as before.
    """
    target = tmp_path / 'target.json'
    if reached == 'file':
        target.write_text('{"secret": true}\n', encoding='utf-8')
    link = tmp_path / 'app.json'
    link.symlink_to(target)
    with pytest.raises(exceptions._SymlinkError) as caught:
        filesystem.read_regular(link, encoding='utf-8', follow=False)
    assert caught.value.path == link
    if reached == 'file':
        text = filesystem.read_regular(link, encoding='utf-8')
        assert text == '{"secret": true}\n'


# ------ helpers


def _delete_as_written(monkeypatch: pytest.MonkeyPatch, target: pathlib.Path) -> None:
    """Delete ``target`` as a write's new text goes into its temp file."""
    real = os.fdopen

    def fdopen(fd: int, *args: Any, **kwargs: Any) -> Any:
        """Delete the target as its new text is written."""
        target.unlink(missing_ok=True)
        return real(fd, *args, **kwargs)

    monkeypatch.setattr(os, 'fdopen', fdopen)


def _set_default_acl(folder: pathlib.Path, acl: str) -> None:
    """Give ``folder`` the default ACL ``acl``; skip where its file system has none."""
    cmd = ['setfacl', '-d', '-m', acl, str(folder)]
    result = subprocess.run(cmd, capture_output=True, text=True)
    if 'Operation not supported' in result.stderr:
        pytest.skip('requires a file system with ACLs')
    assert result.returncode == 0, result.stderr
