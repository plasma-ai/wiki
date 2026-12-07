"""The doctored side of the formatter's control.

It runs a real side and, after each ``update --full`` that exits 0, joins
each row of the root index that the formatter wrapped back onto one line, as
an ``update`` that undoes the formatter would, in place with the index's old
times put back. Every other command passes through unchanged.

usage: <python> -P unwrap.py INDEX COUNT <side argv> <wiki args>

``INDEX`` is the root index, and ``COUNT`` the length of the real side's
argv prefix.
"""

from __future__ import annotations

import os
import pathlib
import subprocess
import sys
from collections.abc import Sequence

__all__ = []

# the command the side doctors, without its --path
_DOCTORED = ['update', '--full']
# the lines around the rows of an index: the fence of its frontmatter, and
# the delimiter below its rows
_FENCE = '---'
_DELIMITER = '***'
# how a row opens
_ROW = '[['


def main(argv: Sequence[str]) -> int:
    """Run the real side, doctor ``update --full``, and return its exit code."""
    # parse arguments
    index, count = pathlib.Path(argv[0]), int(argv[1])
    prefix, args = argv[2 : 2 + count], list(argv[2 + count :])
    # run the real side
    result = subprocess.run(
        [*prefix, *args],
        stdin=subprocess.DEVNULL,
        capture_output=True,
    )
    # join the wrapped rows of the root index
    command = args[: args.index('--path')] if '--path' in args else args
    if (command == _DOCTORED) and (result.returncode == 0):
        text = index.read_text(encoding='utf-8')
        joined = _join(text)
        if joined != text:
            _write_quietly(index, joined.encode('utf-8'))
    # relay the streams and the exit code
    sys.stdout.buffer.write(result.stdout)
    sys.stderr.buffer.write(result.stderr)
    return result.returncode


# ------ helper functions


def _write_quietly(path: pathlib.Path, content: bytes) -> None:
    """Write ``content`` over the file in place and put its old times back."""
    status = os.stat(path)
    with open(path, 'r+b') as handle:
        handle.write(content)
        handle.truncate()
    os.utime(path, ns=(status.st_atime_ns, status.st_mtime_ns))


def _join(text: str) -> str:
    """Return the index ``text`` with each wrapped row on one line.

    The rows lie between the frontmatter and the delimiter. A line there
    that follows a row and opens no row of its own, and no heading, is the
    rest of that row.
    """
    lines = text.split('\n')
    result: list[str] = []
    fences = 0
    rows = False
    for line in lines:
        if fences < 2:
            fences += line == _FENCE
            rows = fences == 2
        elif line == _DELIMITER:
            rows = False
        elif rows and line and result and result[-1].startswith(_ROW):
            if not (line.startswith(_ROW) or line.startswith('#')):
                result[-1] += f' {line}'
                continue
        result.append(line)
    return '\n'.join(result)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
