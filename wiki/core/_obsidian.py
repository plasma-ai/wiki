"""Functions for the Obsidian integration."""

from __future__ import annotations

import importlib.resources
import pathlib
from typing import Union

import wiki.util
from wiki.constants import WIKI_DIR

__all__ = []

# TODO: plugin versions should be periodically updated
_OBSIDIAN_PLUGINS = {
    'obsidian-front-matter-title-plugin': (
        'https://github.com/snezhig/obsidian-front-matter-title'
        '/releases/download/4.1.0/{asset}'
    ),
}
# sha256 per release asset, keyed like _OBSIDIAN_PLUGINS and pinned when the
# version is adopted: the keys are the asset manifest (what the install
# fetches), and release assets are mutable upstream, so the install trusts
# the digest, never the URL -- a swapped artifact is refused
_OBSIDIAN_PLUGIN_DIGESTS = {
    'obsidian-front-matter-title-plugin': {
        'main.js': '56c4a50a9536a42144902a9e0ba8250db768f6ed92592ab85ae8e98ec3335393',
        'manifest.json': (
            'd6df75d19bb005e9b4b05b7f5edc175070420dd85fab11950b9e39f5aebe4648'
        ),
    },
}
# bundled plugins, copied from _assets/plugins/<id>/ into every vault the
# install configures and enabled beside the pinned downloads
_BUNDLED_PLUGINS = ('wiki-root-links',)
# a bundled plugin's files, copied by name from _assets/plugins/<id>/ so
# nothing else in the package folder ever reaches a vault
_BUNDLED_PLUGIN_ASSETS = ('main.js', 'manifest.json')
# the package folder the bundled plugins ship in, one <id>/ folder each
_BUNDLED_PLUGIN_DIR = importlib.resources.files('wiki').joinpath('_assets', 'plugins')
# app.json keys seeded where the vault has none of its own: absolute new
# links make Obsidian's autocomplete write the prefix-free spelling lint reads
_APP_DEFAULTS = {'newLinkFormat': 'absolute'}
# the stock template a missing .wiki/obsidian/ is seeded from
_TEMPLATE_DIR = pathlib.Path(__file__).parent.parent / '_assets' / 'obsidian'


def seed_template(root: pathlib.Path) -> None:
    """Seed a missing ``.wiki/obsidian/`` from the stock template.

    ``init`` seeds a fresh wiki and ``update_config`` re-seeds an
    adopted tree (or one whose ``.wiki/`` was lost), so both get the
    full setup. An existing config directory is left untouched. The
    template is copied as :func:`copy_folder` copies a folder, so its
    files take the mode a new file gets in the wiki, never the package's.
    """
    config_dir = root / WIKI_DIR / 'obsidian'
    if not config_dir.exists():
        if _TEMPLATE_DIR.exists():
            copy_folder(_TEMPLATE_DIR, config_dir)


def is_packaged(path: pathlib.Path) -> bool:
    """Return whether ``path`` lies in the stock template the package ships.

    The package's own files are trusted, and an installer may link them in
    from its cache, as uv's symlink link mode does, so a link among them is
    followed where a link in the wiki is refused.
    """
    return path.is_relative_to(_TEMPLATE_DIR)


def copy_folder(source: pathlib.Path, target: pathlib.Path) -> None:
    """Copy the folder ``source`` into ``target``, as wiki writes a file.

    Each folder is made as ``mkdir`` makes one and each file written by
    :func:`wiki.util.fs.write_atomic`, so a new file or folder takes the
    mode an ordinary create gives it (the umask, or the folder's default
    ACL), and a file that stands keeps its own. A dot-named entry is
    passed over: macOS keeps a ``._<name>`` AppleDouble file beside each
    file on an exFAT or SMB volume, and it is no part of the config. A
    file that is not regular, such as a FIFO, is refused before it is
    read, since its read would wait for a writer, and so is a symlink,
    whose target may be a file outside the wiki, unless it is one of the
    stock template's (:func:`is_packaged`).
    """
    target.mkdir(parents=True, exist_ok=True)
    for entry in sorted(source.iterdir()):
        if entry.name.startswith('.'):
            continue
        if entry.is_dir():
            copy_folder(entry, target / entry.name)
            continue
        data = wiki.util.fs.read_regular(entry, follow=is_packaged(entry))
        wiki.util.fs.write_atomic(target / entry.name, data)


def merge_settings(
    target_data: Union[dict, list],
    source_data: Union[dict, list],
    *,
    name: str,
) -> Union[dict, list]:
    """Merge a top-level Obsidian ``.json`` file's source into its target.

    The install merge policy: arrays are union-merged (source items
    appended when absent) and dicts deep-merged with source winning.
    ``name`` is the merging filename, so the type-mismatch error names
    the offending ``.obsidian/`` file.

    Raises:
        TypeError: If the top-level types cannot merge.

    """
    # union merge for arrays
    if isinstance(source_data, list) and isinstance(target_data, list):
        merged = target_data[:]
        for item in source_data:
            if item not in merged:
                merged.append(item)
        return merged
    # deep merge for dicts
    if isinstance(source_data, dict) and isinstance(target_data, dict):
        return wiki.util.dict.merge(target_data, source_data)
    # handle invalid type
    raise TypeError(
        f'Cannot merge {type(source_data).__name__} into'
        f' {type(target_data).__name__}: .obsidian/{name}'
    )
