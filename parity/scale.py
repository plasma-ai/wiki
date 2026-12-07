"""Functions for generating the scale fixtures.

A scale fixture is a converged wiki of tens or hundreds of thousands of
managed files, written from a seed with invented text, as the Python engine
leaves one: every folder has its index, every index the row of each folder
and page below it, and every page its name, desc and stamps. It times the
Rust engine at sizes no corpus reaches, so no comparison runs on it; the one
CI writes is the small fixture of the system-call count (``syscalls``).

The seed fixes the tree: the same seed and size give the same bytes, the same
modification times and the same commit on every host. A tree holds a folder
for about every nine managed files, each folder below the root one of up to
six beside it, and each page a body of a few paragraphs, with now and then a
link to another page of the wiki by its full name.
"""

from __future__ import annotations

import collections
import functools
import json
import pathlib
import posixpath
import random

from . import fixtures
from .fixtures import _ROOT
from .runner import WIKI_SETTINGS, Corpus

__all__ = []

#: how many managed files, an index or a page, a folder holds on average
PER_FOLDER = 9

# the letters a word is spelled from: a consonant before each vowel
_CONSONANTS = 'bdfgklmnprstvz'
_VOWELS = 'aeiou'
# how many words the vocabulary holds, from which every text is drawn
_WORDS = 2_000
# how many children a folder of the tree has at most
_CHILDREN = 6
# how many paragraphs a body holds, and how many words a paragraph
_PARAGRAPHS = (2, 5)
_SENTENCE = (30, 90)
# how many words a desc holds
_DESC = (3, 9)
# the share of pages that link to another page of the wiki
_LINKED = 0.3


def generate(folder: pathlib.Path, *, files: int, seed: int = 0) -> Corpus:
    """Write a scale fixture of ``files`` managed files to the new folder ``folder``.

    The folder becomes a checkout with one commit, whose wiki root is
    ``wiki``: an index for each folder and pages for the rest of ``files``.

    Args:
        folder: New folder for the checkout.
        files: How many managed files the wiki holds, its indexes among
            them.
        seed: The seed the tree is drawn from.

    Returns:
        The corpus of the checkout.

    Raises:
        ValueError: If ``files`` is below one, or if
            :func:`parity.fixtures.validate` refuses ``folder``.
        RuntimeError: If git cannot commit the tree.

    """
    if files < 1:
        raise ValueError(f'A scale fixture holds at least one file, not {files}.')
    fixtures.validate(folder)
    generator = random.Random(seed)
    words = _vocabulary(generator)
    folders = _folders(generator, words, count=max(1, round(files / PER_FOLDER)))
    pages = _pages(generator, words, folders, count=files - len(folders))
    family = fixtures.Family(
        name=f'scale-{files}',
        tree=functools.partial(_tree, generator, words, folders, pages),
    )
    folder.parent.mkdir(parents=True, exist_ok=True)
    fixtures._write(family, folder)
    return Corpus(label=family.name, checkout=folder, root=_ROOT)


# ------ helper functions


def _vocabulary(generator: random.Random) -> list[str]:
    """Return the invented words every name and text is drawn from, in a fixed order."""
    words: set[str] = set()
    while len(words) < _WORDS:
        word = ''
        for _ in range(generator.randint(2, 4)):
            word += generator.choice(_CONSONANTS) + generator.choice(_VOWELS)
        words.add(word)
    return sorted(words)


def _folders(generator: random.Random, words: list[str], *, count: int) -> list[str]:
    """Return ``count`` folders of the wiki, the root first, each parent before its children.

    The tree grows breadth first: each folder takes one to :data:`_CHILDREN`
    children until there are enough.
    """
    folders = ['']
    waiting = collections.deque([''])
    while len(folders) < count:
        parent = waiting.popleft()
        taken: set[str] = set()
        for _ in range(min(generator.randint(1, _CHILDREN), count - len(folders))):
            name = _name(generator, words, taken)
            child = posixpath.join(parent, name)
            folders.append(child)
            waiting.append(child)
    return folders


def _pages(
    generator: random.Random,
    words: list[str],
    folders: list[str],
    *,
    count: int,
) -> dict[str, list[str]]:
    """Return the names of the ``count`` pages of each folder, shared out by a weight drawn for each."""
    weights = [generator.randint(1, 2 * PER_FOLDER) for _ in folders]
    total = sum(weights)
    shares = [count * weight // total for weight in weights]
    for at in range(count - sum(shares)):
        shares[at % len(shares)] += 1
    children = collections.defaultdict(set)
    for folder in folders[1:]:
        children[posixpath.dirname(folder)].add(posixpath.basename(folder))
    result = {}
    for folder, share in zip(folders, shares):
        taken = set(children[folder])
        result[folder] = [_name(generator, words, taken) for _ in range(share)]
    return result


def _tree(
    generator: random.Random,
    words: list[str],
    folders: list[str],
    pages: dict[str, list[str]],
) -> dict[bytes, bytes]:
    """Return every file of the checkout by its path below it: the settings, the indexes and the pages."""
    names = []
    for folder in folders:
        names.extend(posixpath.join(folder, page) for page in pages[folder])
    descs = {folder: _desc(generator, words) for folder in folders}
    tree = {fixtures._path(WIKI_SETTINGS): (json.dumps({}) + '\n').encode('utf-8')}
    rows = collections.defaultdict(list)
    for folder in folders[1:]:
        label = f'{posixpath.basename(folder)}/'
        row = f'[[{folder}/_index|{label}]]: {descs[folder]}'
        rows[posixpath.dirname(folder)].append((label, row))
    for name in names:
        desc = _desc(generator, words)
        body = _body(generator, words, names)
        tree[fixtures._path(f'{name}.md')] = fixtures._page(name, desc, body)
        label = posixpath.basename(name)
        rows[posixpath.dirname(name)].append((label, f'[[{name}|{label}]]: {desc}'))
    for folder in folders:
        listed = [row for _, row in sorted(rows[folder])]
        name = folder or _ROOT
        path = fixtures._path(posixpath.join(folder, '_index.md'))
        tree[path] = fixtures._index(name, descs[folder], listed)
    return tree


def _name(generator: random.Random, words: list[str], taken: set[str]) -> str:
    """Return a name of one or two words that ``taken`` does not hold, and add it there."""
    while True:
        drawn = generator.sample(words, generator.randint(1, 2))
        name = '-'.join(drawn)
        if name not in taken:
            taken.add(name)
            return name


def _desc(generator: random.Random, words: list[str]) -> str:
    """Return a desc: a short sentence of invented words."""
    drawn = generator.choices(words, k=generator.randint(*_DESC))
    return ' '.join(drawn).capitalize() + '.'


def _body(generator: random.Random, words: list[str], names: list[str]) -> str:
    """Return the body of a page: paragraphs of invented words, now and then with a link to a page."""
    paragraphs = []
    for _ in range(generator.randint(*_PARAGRAPHS)):
        drawn = generator.choices(words, k=generator.randint(*_SENTENCE))
        paragraphs.append(' '.join(drawn).capitalize() + '.')
    if names and (generator.random() < _LINKED):
        paragraphs.append(f'See [[{generator.choice(names)}]].')
    return '\n\n'.join(paragraphs)
