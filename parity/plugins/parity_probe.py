"""The probe of a v1 side: v1's functions, and Python's own, one call at a time.

usage: <a v1 venv's python> parity_probe.py NAMES [--list | --bind | --blocks]

``NAMES`` is a JSON file that maps each name a second engine's probe may
answer under to the function of v1 that stands behind it, as its module and
its name with a colon between them. The functions of :data:`OWN` stand
behind their names without it.

With no option the script answers requests as a second engine's probe
does. Each line of stdin is one request: an object of ``name`` and ``args``,
which gives every parameter of the function its argument by name. Each line
of stdout is the answer to the request of the same line: ``returned`` with
the value, ``raised`` with the exception's type and text, ``unformed`` with
the reason a returned value has no JSON form, or ``invalid`` with the reason
the request is not one the function takes.

``--list`` prints one line for each name: the ``name``, the function behind
it as ``python``, and its ``parameters`` in order. ``--bind`` reads calls as
the recorder leaves them, an object of ``name``, ``args`` and ``kwargs``,
and prints for each the request that makes it: ``args`` with every
parameter by name, the defaults among them, or ``invalid`` for a call the
function's signature does not take. ``--blocks`` reads one path per line,
as a JSON string, and prints the frontmatter block v1 cuts from the file
there: ``block`` with the text, or ``unread`` for a file that is no UTF-8
text.

An argument and a value have the JSON form of ``parity_values``, which the
recorder shares. The script runs inside a v1 side's interpreter, so it
imports nothing from ``parity``; it is run without ``-P``, so that its own
folder, which holds only the modules that interpreter loads, gives it that
form.
"""

from __future__ import annotations

import functools
import importlib
import inspect
import json
import pathlib
import re
import sys
import unicodedata
import warnings
from collections.abc import Callable, Mapping, Sequence
from typing import Any

import parity_values

__all__ = []

# the function that cuts the frontmatter block from the lines of a file
_EXTRACT = 'extract_frontmatter'
# the flag a pattern is compiled under for each letter a request may give
_FLAGS = {
    'i': re.IGNORECASE,
    'm': re.MULTILINE,
    's': re.DOTALL,
    'x': re.VERBOSE,
}


def nfc(text: str) -> str:
    """Return ``text`` in Normalization Form C."""
    return unicodedata.normalize('NFC', text)


def re_search(pattern: str, flags: str, text: str) -> Any:
    """Return the first match of ``pattern`` in ``text``, as ``re.search`` finds it.

    ``flags`` holds the letters of the flags the pattern is compiled under
    (``i``, ``m``, ``s``, ``x``), here and in every function below. A match
    is the list :func:`_match` writes, and no match is ``None``.
    """
    found = _compile(pattern, flags).search(text)
    return None if found is None else _match(found)


def re_match(pattern: str, flags: str, text: str) -> Any:
    """Return the match of ``pattern`` at the start of ``text``, as ``re.match`` finds it."""
    found = _compile(pattern, flags).match(text)
    return None if found is None else _match(found)


def re_fullmatch(pattern: str, flags: str, text: str) -> Any:
    """Return the match of ``pattern`` over all of ``text``, as ``re.fullmatch`` finds it."""
    found = _compile(pattern, flags).fullmatch(text)
    return None if found is None else _match(found)


def re_finditer(pattern: str, flags: str, text: str) -> list[Any]:
    """Return every match of ``pattern`` in ``text``, as ``re.finditer`` gives them."""
    return [_match(found) for found in _compile(pattern, flags).finditer(text)]


def re_findall(pattern: str, flags: str, text: str) -> list[Any]:
    """Return what ``re.findall`` lists for ``pattern`` in ``text``."""
    return _compile(pattern, flags).findall(text)


def re_split(pattern: str, flags: str, text: str) -> list[Any]:
    """Return the pieces ``re.split`` cuts ``text`` into at ``pattern``."""
    return _compile(pattern, flags).split(text)


def re_sub(pattern: str, flags: str, text: str, repl: str) -> str:
    """Return ``text`` with each match of ``pattern`` replaced by ``repl``, as ``re.sub`` does."""
    return _compile(pattern, flags).sub(repl, text)


def re_escape(text: str) -> str:
    """Return ``text`` with every special character escaped, as ``re.escape`` does."""
    return re.escape(text)


#: Python's own behavior, under the names a second engine's probe answers
OWN: Mapping[str, Callable[..., Any]] = {
    'nfc': nfc,
    're_search': re_search,
    're_match': re_match,
    're_fullmatch': re_fullmatch,
    're_finditer': re_finditer,
    're_findall': re_findall,
    're_split': re_split,
    're_sub': re_sub,
    're_escape': re_escape,
}


def main(argv: Sequence[str]) -> int:
    """Answer one line of stdout for each line of stdin, or list the names."""
    functions = _functions(pathlib.Path(argv[0]))
    mode = argv[1] if len(argv) > 1 else ''
    if mode == '--list':
        for name, function in functions.items():
            listed = {
                'name': name,
                'python': f'{function.__module__}.{function.__qualname__}',
                'parameters': list(_signature(function).parameters),
            }
            print(_text(listed))
        return 0
    answer = {'': _answer, '--bind': _bind, '--blocks': _block}[mode]
    for line in sys.stdin.buffer:
        print(_text(answer(functions, json.loads(line))))
    return 0


# ------ helper functions


def _compile(pattern: str, flags: str) -> re.Pattern[str]:
    """Compile ``pattern`` under the flag letters ``flags``, with no warning.

    ``re.compile`` warns of a set it may read otherwise one day, on stderr,
    which is no part of an answer.
    """
    bits = 0
    for letter in flags:
        bits |= _FLAGS[letter]
    with warnings.catch_warnings():
        warnings.simplefilter('ignore', FutureWarning)
        return re.compile(pattern, bits)


def _match(found: re.Match[str]) -> list[Any]:
    """Return a match as JSON data: its spans, then its named groups.

    The first item lists the span of each group by its number, the whole
    match first: a pair of positions, each a count of code points, or
    ``None`` for a group that took no part. The second lists each named
    group in the order of the pattern, as its name and its span.
    """
    spans = [
        None if found.span(group) == (-1, -1) else list(found.span(group))
        for group in range(found.re.groups + 1)
    ]
    names = sorted(found.re.groupindex.items(), key=lambda item: item[1])
    return [spans, [[name, spans[group]] for name, group in names]]


def _functions(path: pathlib.Path) -> dict[str, Callable[..., Any]]:
    """Return the function behind each name: Python's own, then v1's.

    Raises:
        ValueError: If the file at ``path`` gives a name of :data:`OWN`.

    """
    functions = dict(OWN)
    for name, target in json.loads(path.read_text(encoding='utf-8')).items():
        if name in OWN:
            raise ValueError(f"{name!r} is a name of Python's own behavior.")
        module, _, attribute = target.partition(':')
        functions[name] = getattr(importlib.import_module(module), attribute)
    return functions


def _answer(
    functions: Mapping[str, Callable[..., Any]], request: Any
) -> dict[str, Any]:
    """Return what the function a request names does with its arguments."""
    try:
        function, given = functions[request['name']], request['args']
        signature = _signature(function)
        if set(given) != set(signature.parameters):
            raise TypeError(
                f'the arguments are {sorted(given)}, and the parameters'
                f' {sorted(signature.parameters)}'
            )
        # NOTE: in the order of the parameters, which is how the arguments
        #   fall into the positional and the named ones
        rebuilt = {
            name: parity_values.rebuild(given[name]) for name in signature.parameters
        }
        bound = inspect.BoundArguments(signature, rebuilt)  # type: ignore[arg-type]
    except (KeyError, TypeError) as e:
        return {'invalid': f'{type(e).__name__}: {e}'}
    try:
        return parity_values.returned(function(*bound.args, **bound.kwargs))
    except Exception as e:
        return parity_values.raised(e)


def _bind(functions: Mapping[str, Callable[..., Any]], call: Any) -> dict[str, Any]:
    """Return the request that makes a recorded call, every parameter by name."""
    try:
        signature = _signature(functions[call['name']])
        args = parity_values.rebuild(call['args'])
        kwargs = parity_values.rebuild(call['kwargs'])
        bound = signature.bind(*args, **kwargs)
        bound.apply_defaults()
        return {
            'args': {
                name: parity_values.plain(value)
                for name, value in bound.arguments.items()
            }
        }
    except (KeyError, TypeError) as e:
        return {'invalid': f'{type(e).__name__}: {e}'}


def _block(functions: Mapping[str, Callable[..., Any]], path: Any) -> dict[str, Any]:
    """Return the frontmatter block v1 cuts from the file at ``path``.

    The file is read and split as the engine reads and splits a page.
    """
    try:
        text = pathlib.Path(path).read_text(encoding='utf-8')
    except UnicodeDecodeError as e:
        return {'unread': f'{e}'}
    block, _ = functions[_EXTRACT](text.split('\n'))
    return {'block': block}


@functools.cache
def _signature(function: Callable[..., Any]) -> inspect.Signature:
    """Return the signature of ``function``, read once."""
    return inspect.signature(function)


def _text(data: Any) -> str:
    """Return JSON data as the one text two equal values share."""
    return json.dumps(data, sort_keys=True)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
