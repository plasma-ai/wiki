"""The one writer of a harness file that is read while it is written."""

from __future__ import annotations

import os
import pathlib
import tempfile

__all__ = []


def replace(path: pathlib.Path, data: bytes) -> None:
    """Write ``data`` to ``path``, whole or not at all.

    Another worker, another run or a reader after a run that was cut short
    may read the file while it is written: a file written in place would be
    read half made. So the data goes to a temporary file in the same folder,
    which then takes the file's name, and a write that fails leaves no
    temporary file.
    """
    path.parent.mkdir(parents=True, exist_ok=True)
    handle, temporary = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(handle, 'wb') as stream:
            stream.write(data)
        os.replace(temporary, path)
    finally:
        if os.path.lexists(temporary):
            os.unlink(temporary)
