"""Format Markdown files as the repository's hook does, and answer for each.

usage: <the formatter venv's python> -I formatter.py ROOT ARG ...

stdin holds a JSON list of paths relative to ``ROOT``. Each file is handed to
mdformat's command line by itself, with ``ARG ...``, in this one process: the
command line formats a file in place, and refuses one whose output renders
otherwise than its input, which it leaves as it was. stdout is one JSON
object that holds the reason of each file the formatter refused, by its path;
a file it does not name was formatted or left as it stood.

Run with ``-I`` so neither the script's folder nor a variable of the caller
reaches the interpreter.
"""

from __future__ import annotations

import contextlib
import importlib
import io
import json
import pathlib
import sys
from collections.abc import Sequence

__all__ = [
    'main',
]


def main(argv: Sequence[str]) -> int:
    """Format each file stdin names below ``argv[0]``, and print the refusals."""
    # NOTE: the formatter's packages are in the formatter venv alone, which
    #   runs this script; the harness's environment, which collects it for
    #   its doctests, holds none of them
    cli = importlib.import_module('mdformat._cli')
    root, args = pathlib.Path(argv[0]), list(argv[1:])
    refused = {}
    for relpath in json.loads(sys.stdin.read()):
        # the command line prints a refusal to stderr and returns 1
        printed = io.StringIO()
        with contextlib.redirect_stderr(printed):
            try:
                code = cli.run([f'{root / relpath}', *args])
            except Exception as e:
                code = 1
                printed.write(f'{type(e).__name__}: {e}')
        if code != 0:
            refused[relpath] = ' '.join(printed.getvalue().split())
    sys.stdout.write(json.dumps(refused))
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
