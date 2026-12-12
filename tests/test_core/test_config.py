"""Behavioral tests for ``Wiki.update_config``.

The Obsidian install: staged plugin downloads (stubbed at the
``_download`` boundary), the bundled plugin copied from the package,
config merging, returned warnings vs notices, and the ``OFFLINE_MODE``
matrix.
"""

from __future__ import annotations

import hashlib
import json
import os
import pathlib
import re
import shutil
from typing import Any, Optional, Union

import pytest

from wiki.constants import OFFLINE_MODE
from wiki.core import _obsidian
from wiki.core.wiki import Wiki

from ._helpers import _capture_notices

__all__ = [
    'test_update_config_installs_plugin',
    'test_update_config_installs_bundled_plugin',
    'test_update_config_bundled_plugin_survives_existing_staged_dir',
    'test_update_config_refuses_a_checksum_mismatch',
    'test_update_config_interrupt_leaves_no_temp_file',
    'test_update_config_offline_warns',
    'test_update_config_keeps_notices_off_warnings',
    'test_update_config_preserves_existing',
    'test_update_config_seeds_the_link_format_once',
    'test_update_config_is_idempotent',
    'test_update_config_seeds_missing_config_dir',
    'test_setup_follows_the_links_of_a_template_an_installer_linked_in',
    'test_update_config_refuses_a_staged_plugin_file_that_is_a_symlink',
    'test_update_config_takes_a_staged_file_for_no_config',
    'test_init_and_update_config_write_at_a_new_files_mode',
    'test_update_config_passes_over_dot_named_entries',
    'test_update_config_refuses_a_file_that_is_not_regular',
    'test_update_config_rejects_type_mismatch',
    'test_update_config_reports_malformed_target_json',
    'test_update_config_reports_malformed_enabled_list',
    'test_update_config_offline_mode',
    'test_update_config_rejects_bad_offline_mode',
    'test_init_rejects_bad_offline_mode_before_scaffolding',
]


# ------ fixtures


@pytest.fixture
def _stub_download(monkeypatch: pytest.MonkeyPatch) -> None:
    """Stub the plugin download with a marker write (no real network).

    The digest pins follow the marker bytes, so the stubbed install
    passes the checksum gate the way a genuinely pinned release does.
    """

    def download(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Write marker bytes instead of fetching from the network."""
        target.write_bytes(b'CODE')

    monkeypatch.setattr(Wiki, '_download', download)
    digest = hashlib.sha256(b'CODE').hexdigest()
    for plugin, digests in _obsidian._OBSIDIAN_PLUGIN_DIGESTS.items():
        monkeypatch.setitem(
            _obsidian._OBSIDIAN_PLUGIN_DIGESTS,
            plugin,
            dict.fromkeys(digests, digest),
        )


# ------ plugin install and merge


@pytest.mark.usefixtures('_stub_download')
def test_update_config_installs_plugin(tmp_path: pathlib.Path) -> None:
    """``update_config`` installs the staged plugin into ``.obsidian/``."""
    # init seeds the front matter title plugin into .wiki/obsidian
    wiki = Wiki(tmp_path)
    wiki.init()

    # update_config copies settings, downloads code, and enables the plugin
    warnings = wiki.update_config()
    assert warnings == []
    plugin_id = 'obsidian-front-matter-title-plugin'
    plugin = tmp_path / '.obsidian' / 'plugins' / plugin_id
    assert (plugin / 'main.js').read_bytes() == b'CODE'
    assert (plugin / 'manifest.json').read_bytes() == b'CODE'
    assert (plugin / 'data.json').is_file()
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    assert plugin_id in json.loads(cp_file.read_text(encoding='utf-8'))
    # installed assets honor the umask like every write_atomic surface,
    # never mkstemp's owner-only temp mode
    umask = os.umask(0)
    os.umask(umask)
    expected = 0o666 & ~umask
    assert (plugin / 'main.js').stat().st_mode & 0o777 == expected
    assert (plugin / 'manifest.json').stat().st_mode & 0o777 == expected


@pytest.mark.parametrize(
    argnames=('enabled', 'expected_enabled'),
    argvalues=[
        pytest.param(
            None,
            ['obsidian-front-matter-title-plugin', 'wiki-root-links'],
            id='absent',
        ),
        pytest.param(
            ['other-plugin'],
            ['other-plugin', 'obsidian-front-matter-title-plugin', 'wiki-root-links'],
            id='without-id',
        ),
        pytest.param(
            ['wiki-root-links'],
            ['wiki-root-links', 'obsidian-front-matter-title-plugin'],
            id='with-id',
        ),
    ],
)
def test_update_config_installs_bundled_plugin(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    enabled: Optional[list[str]],
    expected_enabled: list[str],
) -> None:
    """``update_config`` copies the bundled plugin from the package and enables it.

    The plugin ships beside the modules, so the install needs no
    network: offline, the only warning is the Front Matter Title skip.
    The vault folder holds the plugin's two files and nothing else, and
    the id is enabled exactly once whatever ``community-plugins.json``
    held before the run.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    monkeypatch.setenv(OFFLINE_MODE, 'true')

    # seed the enabled-plugins list the run starts from
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    if enabled is not None:
        cp_file.parent.mkdir()
        cp_file.write_text(json.dumps(enabled), encoding='utf-8')

    # the plugin files are the packaged assets, byte for byte
    plugin_id = 'wiki-root-links'
    warnings = wiki.update_config()
    source = _obsidian._BUNDLED_PLUGIN_DIR / plugin_id
    plugin = tmp_path / '.obsidian' / 'plugins' / plugin_id
    for asset in ('main.js', 'manifest.json'):
        assert (plugin / asset).read_bytes() == (source / asset).read_bytes()
    # and nothing else: the vault folder holds exactly the named assets
    installed = sorted(entry.name for entry in plugin.iterdir())
    assert installed == sorted(_obsidian._BUNDLED_PLUGIN_ASSETS)
    # installed assets honor the umask like every write_atomic surface,
    # never mkstemp's owner-only temp mode
    umask = os.umask(0)
    os.umask(umask)
    expected = 0o666 & ~umask
    for asset in ('main.js', 'manifest.json'):
        assert (plugin / asset).stat().st_mode & 0o777 == expected
    # enabled once, appended after any prior entries (an ordered union)
    merged = json.loads(cp_file.read_text(encoding='utf-8'))
    assert merged == expected_enabled
    # the offline skip is the only warning; the bundled install never warns
    warning_count = len(warnings)
    assert warning_count == 1
    warning, *_ = warnings
    assert 'OFFLINE_MODE' in warning
    assert plugin_id not in warning


def test_update_config_bundled_plugin_survives_existing_staged_dir(
    tmp_path: pathlib.Path,
) -> None:
    """The bundled install does not depend on the staged tree.

    A ``.wiki/obsidian/`` that carries neither ``plugins/`` nor
    ``community-plugins.json`` is left as it is (it exists, so it is not
    re-seeded), yet the plugin directory is still copied and the id
    still enabled: both steps read the package and the vault only.
    """
    wiki = Wiki(tmp_path)
    wiki.init()

    # the staged tree carries neither plugins/ nor community-plugins.json
    config_dir = tmp_path / '.wiki' / 'obsidian'
    shutil.rmtree(config_dir / 'plugins')
    (config_dir / 'community-plugins.json').unlink()

    # no staged plugin means no download and no warning
    assert wiki.update_config() == []
    # the staged tree is left as it is: neither path is recreated
    assert not (config_dir / 'plugins').exists()
    assert not (config_dir / 'community-plugins.json').exists()
    # the plugin is still copied and enabled from the package and the vault
    plugin_id = 'wiki-root-links'
    plugin = tmp_path / '.obsidian' / 'plugins' / plugin_id
    assert (plugin / 'main.js').is_file()
    assert (plugin / 'manifest.json').is_file()
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    enabled = json.loads(cp_file.read_text(encoding='utf-8'))
    assert enabled == [plugin_id]


def test_update_config_refuses_a_checksum_mismatch(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A download failing its pinned digest is refused, never installed.

    Release assets are mutable upstream, so the install trusts the
    pinned digest, not the URL: a swapped artifact is discarded before
    it reaches the vault, the warning names the mismatch (a refusal,
    not a network hiccup), and no staged temp file is left behind.
    """
    wiki = Wiki(tmp_path)
    wiki.init()

    # the fetched bytes do not match the real pinned digests
    def tampered(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Write bytes that fail the pinned-digest check."""
        target.write_bytes(b'EVIL')

    monkeypatch.setattr(Wiki, '_download', tampered)

    # the mismatch is refused with a warning naming the digest failure
    warnings = wiki.update_config()
    assert any('refused' in warning.lower() for warning in warnings)
    assert any('digest' in warning.lower() for warning in warnings)

    # nothing installed: no plugin code, no stray staged temp files
    plugin_id = 'obsidian-front-matter-title-plugin'
    plugin = tmp_path / '.obsidian' / 'plugins' / plugin_id
    assert not (plugin / 'main.js').exists()
    assert not [path for path in plugin.iterdir() if path.name.startswith('.')]
    # settings and the enabled-plugins list still apply (soft failure)
    assert (plugin / 'data.json').is_file()
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    assert plugin_id in json.loads(cp_file.read_text(encoding='utf-8'))


@pytest.mark.usefixtures('_stub_download')
@pytest.mark.parametrize('step', ['create', 'download', 'swap'])
def test_update_config_interrupt_leaves_no_temp_file(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    step: str,
) -> None:
    """An interrupt while plugin code is fetched or installed leaves no temp file.

    A Ctrl-C can land as a temp file's create returns, during a fetch,
    or before the swaps that put the fetched files in place; each temp
    file is discarded, and no asset is left half installed.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    plugin = tmp_path / '.obsidian' / 'plugins' / 'obsidian-front-matter-title-plugin'
    real_open = os.open
    real_replace = os.replace
    real_download = Wiki._download
    armed = False

    def create(*args: Any, **kwargs: Any) -> int:
        """Create the file, then raise as a Ctrl-C landing just after, once armed."""
        fd = real_open(*args, **kwargs)
        if armed:
            raise KeyboardInterrupt
        return fd

    def first(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Fetch the first asset, and arm the next create's interrupt."""
        nonlocal armed
        real_download(self, url, target)
        armed = True

    def download(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Fetch each asset, and raise as a Ctrl-C would once the second is fetched."""
        real_download(self, url, target)
        if target.name.startswith('.manifest.json.'):
            raise KeyboardInterrupt

    def swap(src: Any, dst: Any) -> None:
        """Raise as a Ctrl-C would, before any fetched file is in place."""
        if pathlib.Path(dst).name in ('main.js', 'manifest.json'):
            raise KeyboardInterrupt
        real_replace(src, dst)

    with monkeypatch.context() as patch:
        if step == 'create':
            patch.setattr(Wiki, '_download', first)
            patch.setattr(os, 'open', create)
        elif step == 'download':
            patch.setattr(Wiki, '_download', download)
        else:
            patch.setattr(os, 'replace', swap)
        with pytest.raises(KeyboardInterrupt):
            wiki.update_config()
    assert sorted(path.name for path in plugin.iterdir()) == ['data.json']


def test_update_config_offline_warns(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A failed plugin download warns but still applies local config."""
    # init seeds the front matter title plugin into .wiki/obsidian
    wiki = Wiki(tmp_path)
    wiki.init()

    # stub the download boundary to simulate a failure
    def offline(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Raise as if the download failed."""
        raise OSError('no network')

    monkeypatch.setattr(Wiki, '_download', offline)

    # the failed download is a soft failure (warning, not error)
    warnings = wiki.update_config()
    assert any('could not download' in warning.lower() for warning in warnings)

    # settings and the enabled-plugins list are still written
    plugin_id = 'obsidian-front-matter-title-plugin'
    plugin = tmp_path / '.obsidian' / 'plugins' / plugin_id
    assert (plugin / 'data.json').is_file()
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    assert plugin_id in json.loads(cp_file.read_text(encoding='utf-8'))


@pytest.mark.usefixtures('_stub_download')
def test_update_config_keeps_notices_off_warnings(tmp_path: pathlib.Path) -> None:
    """Restoring the root marker is a notice, never a returned warning.

    The returned warnings mean setup needs another run and gate the
    CLI's success output, so an informational restoration must ride the
    notice channel (stderr) instead of masquerading as a failed plugin
    download.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    (tmp_path / '.wiki' / 'settings.json').unlink()
    notices = _capture_notices(wiki)

    # the marker is restored and announced, with no warnings returned
    assert wiki.update_config() == []
    assert 'Restored missing' in '\n'.join(event.description for event in notices)
    assert (tmp_path / '.wiki' / 'settings.json').is_file()


@pytest.mark.usefixtures('_stub_download')
def test_update_config_preserves_existing(tmp_path: pathlib.Path) -> None:
    """``update_config`` merges into existing config without clobbering it."""
    # init seeds the front matter title plugin into .wiki/obsidian
    wiki = Wiki(tmp_path)
    wiki.init()

    # seed an unrelated enabled plugin and a top-level app.json
    obsidian_dir = tmp_path / '.obsidian'
    (obsidian_dir / 'plugins' / 'other-plugin').mkdir(parents=True)
    (obsidian_dir / 'plugins' / 'other-plugin' / 'main.js').write_bytes(b'OTHER')
    (obsidian_dir / 'community-plugins.json').write_text(
        json.dumps(['other-plugin']),
        encoding='utf-8',
    )
    (obsidian_dir / 'app.json').write_text(
        json.dumps({'existing': 1}),
        encoding='utf-8',
    )
    config_dir = tmp_path / '.wiki' / 'obsidian'
    (config_dir / 'app.json').write_text(
        json.dumps({'setting': True}),
        encoding='utf-8',
    )

    wiki.update_config()

    # the unrelated plugin and its enabled entry survive
    other_main = obsidian_dir / 'plugins' / 'other-plugin' / 'main.js'
    assert other_main.read_bytes() == b'OTHER'
    enabled = json.loads(
        (obsidian_dir / 'community-plugins.json').read_text(encoding='utf-8')
    )
    assert 'other-plugin' in enabled
    assert 'obsidian-front-matter-title-plugin' in enabled

    # the top-level app.json is deep-merged, not replaced, and gains the
    # seeded link format it had no value for
    app = json.loads((obsidian_dir / 'app.json').read_text(encoding='utf-8'))
    assert app == {'existing': 1, 'setting': True, 'newLinkFormat': 'absolute'}


@pytest.mark.parametrize(
    argnames=('app', 'staged', 'expected_app'),
    argvalues=[
        pytest.param(None, None, {'newLinkFormat': 'absolute'}, id='absent'),
        pytest.param(
            {'existing': 1},
            None,
            {'existing': 1, 'newLinkFormat': 'absolute'},
            id='without-key',
        ),
        pytest.param(
            {'newLinkFormat': 'relative'},
            None,
            {'newLinkFormat': 'relative'},
            id='chosen',
        ),
        pytest.param(
            None,
            {'newLinkFormat': 'relative'},
            {'newLinkFormat': 'relative'},
            id='staged',
        ),
    ],
)
@pytest.mark.usefixtures('_stub_download')
def test_update_config_seeds_the_link_format_once(
    tmp_path: pathlib.Path,
    app: Optional[dict[str, Any]],
    staged: Optional[dict[str, Any]],
    expected_app: dict[str, Any],
) -> None:
    """``update_config`` seeds the new-link format only where the vault has none.

    Obsidian's autocomplete then writes the prefix-free form lint reads,
    while a format a user has chosen stays as chosen on every later run,
    as does one the staged ``.wiki/obsidian/app.json`` carries, which the
    merge writes to the vault before the seed step looks.
    """
    wiki = Wiki(tmp_path)
    wiki.init()

    # seed the vault's app.json the run starts from
    app_file = tmp_path / '.obsidian' / 'app.json'
    if app is not None:
        app_file.parent.mkdir(exist_ok=True)
        app_file.write_text(json.dumps(app), encoding='utf-8')
    # stage app.json in the tool's own form: an absent vault file is created as
    # a verbatim copy of it, so the second run's rewrite must match its bytes
    if staged is not None:
        staged_file = tmp_path / '.wiki' / 'obsidian' / 'app.json'
        staged_file.write_text(json.dumps(staged, indent=2) + '\n', encoding='utf-8')

    wiki.update_config()
    seeded = json.loads(app_file.read_text(encoding='utf-8'))
    assert seeded == expected_app
    # a second run changes nothing
    before = app_file.read_bytes()
    wiki.update_config()
    assert app_file.read_bytes() == before


@pytest.mark.usefixtures('_stub_download')
def test_update_config_is_idempotent(tmp_path: pathlib.Path) -> None:
    """Re-running ``update_config`` leaves the merged config unchanged."""
    wiki = Wiki(tmp_path)
    wiki.init()

    # first run materializes the config
    wiki.update_config()
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    first = cp_file.read_text(encoding='utf-8')

    # a second run must not duplicate the enabled-plugin entry
    wiki.update_config()
    assert cp_file.read_text(encoding='utf-8') == first
    enabled = json.loads(first)
    assert enabled.count('obsidian-front-matter-title-plugin') == 1
    assert enabled.count('wiki-root-links') == 1


@pytest.mark.usefixtures('_stub_download')
def test_update_config_seeds_missing_config_dir(tmp_path: pathlib.Path) -> None:
    """A missing ``.wiki/obsidian`` is seeded from the stock template.

    An adopted index tree (or a wiki whose ``.wiki/`` was lost) has no
    staged Obsidian config, and ``init`` refuses to re-run on it, so
    ``update_config`` must seed the staging directory itself and complete
    the full setup rather than aborting on an internal path.
    """
    # a wiki that was never initialized has no .wiki/obsidian
    wiki = Wiki(tmp_path)
    assert wiki.update_config() == []

    # the staging directory is seeded and the plugin fully installed
    plugin_id = 'obsidian-front-matter-title-plugin'
    config_dir = tmp_path / '.wiki' / 'obsidian'
    assert (config_dir / 'community-plugins.json').is_file()
    assert (config_dir / 'plugins' / plugin_id / 'data.json').is_file()
    cp_file = tmp_path / '.obsidian' / 'community-plugins.json'
    assert plugin_id in json.loads(cp_file.read_text(encoding='utf-8'))


def test_setup_follows_the_links_of_a_template_an_installer_linked_in(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A stock template whose files are links into an installer's cache seeds the wiki.

    An installer may link a package's files in from its cache, as uv's
    symlink link mode does. The package's own files are trusted, so the
    check and the install follow those links, where a link in the wiki is
    refused, and the staged config takes regular copies.
    """
    linked = tmp_path / 'package' / 'obsidian'
    for path in sorted(_obsidian._TEMPLATE_DIR.rglob('*')):
        if path.is_file():
            link = linked / path.relative_to(_obsidian._TEMPLATE_DIR)
            link.parent.mkdir(parents=True, exist_ok=True)
            link.symlink_to(path)
    monkeypatch.setattr(_obsidian, '_TEMPLATE_DIR', linked)
    monkeypatch.setattr('wiki.core.wiki._TEMPLATE_DIR', linked)
    root = tmp_path / 'wiki'
    root.mkdir()
    monkeypatch.setenv(OFFLINE_MODE, 'true')

    wiki = Wiki(root)
    wiki._check_vault()
    wiki.init()
    assert len(wiki.update_config()) == 1
    staged = root / '.wiki' / 'obsidian'
    copied = sorted(path for path in staged.rglob('*') if not path.is_dir())
    assert copied
    assert not any(path.is_symlink() for path in copied)


def test_update_config_refuses_a_staged_plugin_file_that_is_a_symlink(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A staged plugin file that links out of the wiki is refused, and none is copied.

    The link could reach a private file, whose text would then land in
    the vault, so the install reads each staged file without following a
    link, and names the link it meets.
    """
    monkeypatch.setenv(OFFLINE_MODE, 'true')
    root = tmp_path / 'wiki'
    root.mkdir()
    wiki = Wiki(root)
    wiki.init()
    secret = tmp_path / 'secret.json'
    secret.write_text('{"key": 1}\n', encoding='utf-8')
    plugin = root / '.wiki' / 'obsidian' / 'plugins' / 'helper'
    plugin.mkdir()
    (plugin / 'data.json').symlink_to(secret)

    with pytest.raises(
        ValueError,
        match=r'\.wiki/obsidian/plugins/helper/data\.json is a symlink',
    ):
        wiki.update_config()
    assert not (root / '.obsidian' / 'plugins' / 'helper' / 'data.json').exists()


def test_update_config_takes_a_staged_file_for_no_config(
    tmp_path: pathlib.Path,
) -> None:
    """A file where ``.wiki/obsidian`` goes stages nothing, so the install still runs.

    ``wiki config`` refuses such a file before its first write; a direct
    call holds no staged plugin and no staged JSON, so it installs the
    bundled plugin and the vault files built from it alone.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    config_dir = tmp_path / '.wiki' / 'obsidian'
    shutil.rmtree(config_dir)
    config_dir.write_text('', encoding='utf-8')

    # no staged plugin means no download and no warning
    assert wiki.update_config() == []
    obsidian_dir = tmp_path / '.obsidian'
    plugin = obsidian_dir / 'plugins' / 'wiki-root-links'
    assert sorted(entry.name for entry in plugin.iterdir()) == sorted(
        _obsidian._BUNDLED_PLUGIN_ASSETS
    )
    cp_file = obsidian_dir / 'community-plugins.json'
    assert json.loads(cp_file.read_text(encoding='utf-8')) == ['wiki-root-links']
    assert (obsidian_dir / 'app.json').is_file()


@pytest.mark.usefixtures('_stub_download')
def test_init_and_update_config_write_at_a_new_files_mode(
    tmp_path: pathlib.Path,
) -> None:
    """The template and the staged plugin take a new file's mode, never the package's.

    Every file and folder ``init`` seeds into ``.wiki/obsidian/`` and
    ``update_config`` copies into ``.obsidian/`` is made as any new one
    is, under the umask, while a vault file that stands keeps its mode.
    """
    # the umask every file and folder is made under
    creation_mask = 0o027
    umask = os.umask(creation_mask)
    try:
        wiki = Wiki(tmp_path)
        wiki.init()
        wiki.update_config()
        # the seeded template and the copied plugin each hold files and
        # folders, so the mode of each kind is judged in both
        seeded = list((tmp_path / '.wiki' / 'obsidian').rglob('*'))
        copied = list((tmp_path / '.obsidian' / 'plugins').rglob('*'))
        assert {path.is_dir() for path in seeded} == {True, False}
        assert {path.is_dir() for path in copied} == {True, False}
        for path in [*seeded, *copied]:
            expected = (0o777 if path.is_dir() else 0o666) & ~creation_mask
            assert path.stat().st_mode & 0o777 == expected, path
        # the vault's own file keeps its mode under the staged settings
        plugin = (
            tmp_path / '.obsidian' / 'plugins' / 'obsidian-front-matter-title-plugin'
        )
        (plugin / 'data.json').chmod(0o600)
        wiki.update_config()
        assert (plugin / 'data.json').stat().st_mode & 0o777 == 0o600
    finally:
        os.umask(umask)


def test_update_config_passes_over_dot_named_entries(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A dot-named entry of the staged config is neither read nor copied.

    macOS keeps a ``._<name>`` AppleDouble file of binary metadata beside
    each file on an exFAT or SMB volume: one beside
    ``community-plugins.json`` is no JSON, and one beside a plugin's
    folder is no plugin, so neither stops the install or reaches the vault.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    monkeypatch.setenv(OFFLINE_MODE, 'true')
    appledouble = b'\x00\x05\x16\x07\x00\x02\x00\x00Mac OS X\xff'
    config_dir = tmp_path / '.wiki' / 'obsidian'
    plugin_id = 'obsidian-front-matter-title-plugin'
    for name in (
        '._community-plugins.json',
        'plugins/._obsidian-front-matter-title-plugin',
        f'plugins/{plugin_id}/._data.json',
        f'plugins/{plugin_id}/.DS_Store',
    ):
        (config_dir / name).write_bytes(appledouble)
    (config_dir / 'plugins' / '.hidden').mkdir()
    (config_dir / 'plugins' / '.hidden' / 'data.json').write_text(
        '{}', encoding='utf-8'
    )

    warnings = wiki.update_config()
    assert len(warnings) == 1
    obsidian_dir = tmp_path / '.obsidian'
    assert sorted(path.name for path in obsidian_dir.iterdir()) == [
        'app.json',
        'community-plugins.json',
        'plugins',
    ]
    assert sorted(path.name for path in (obsidian_dir / 'plugins').iterdir()) == [
        plugin_id,
        'wiki-root-links',
    ]
    assert sorted(
        path.name for path in (obsidian_dir / 'plugins' / plugin_id).iterdir()
    ) == ['data.json']


@pytest.mark.parametrize(
    argnames='fifo',
    argvalues=[
        pytest.param('.wiki/obsidian/plugins/notes/data.json', id='staged-plugin'),
        pytest.param('.wiki/obsidian/app.json', id='staged-json'),
        pytest.param('.obsidian/app.json', id='vault-app'),
        pytest.param('.obsidian/community-plugins.json', id='vault-plugins'),
    ],
)
def test_update_config_refuses_a_file_that_is_not_regular(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    fifo: str,
) -> None:
    """A file of the staged config or the vault that is a FIFO is refused, never read.

    A read of a FIFO waits for a writer, so each file the install reads is
    judged on its open descriptor, and the install stops, naming it
    relative to the wiki root.
    """
    wiki = Wiki(tmp_path)
    wiki.init()
    monkeypatch.setenv(OFFLINE_MODE, 'true')
    staged = tmp_path / '.wiki' / 'obsidian' / 'plugins' / 'notes' / 'data.json'
    staged.parent.mkdir()
    staged.write_text('{}\n', encoding='utf-8')
    wiki.update_config()
    (tmp_path / fifo).unlink(missing_ok=True)
    os.mkfifo(tmp_path / fifo)

    message = rf'^Cannot read {re.escape(fifo)} \(not a regular file\)\.$'
    with pytest.raises(ValueError, match=message):
        wiki.update_config()


# ------ config validation


@pytest.mark.parametrize(
    argnames=('staged', 'vault'),
    argvalues=[
        pytest.param([1, 2], {'a': 1}, id='staged-list'),
        pytest.param(None, [1, 2], id='vault-list'),
    ],
)
@pytest.mark.usefixtures('_stub_download')
def test_update_config_rejects_type_mismatch(
    tmp_path: pathlib.Path,
    staged: Optional[list[int]],
    vault: Union[dict[str, int], list[int]],
) -> None:
    """``update_config`` raises on a top-level JSON type mismatch naming the file.

    A staged list against a vault dict fails in the staged merge; a vault
    list with nothing staged reaches the app.json seed step, which has no
    keys to keep and must refuse through the same merge rather than crash.
    """
    wiki = Wiki(tmp_path)
    wiki.init()

    # the staged side, when present, and the vault side cannot be merged
    config_dir = tmp_path / '.wiki' / 'obsidian'
    if staged is not None:
        (config_dir / 'app.json').write_text(json.dumps(staged), encoding='utf-8')
    obsidian_dir = tmp_path / '.obsidian'
    obsidian_dir.mkdir(exist_ok=True)
    (obsidian_dir / 'app.json').write_text(json.dumps(vault), encoding='utf-8')

    with pytest.raises(TypeError, match=r'\.obsidian/app\.json'):
        wiki.update_config()


@pytest.mark.parametrize(
    argnames='staged',
    argvalues=[pytest.param(True, id='merged'), pytest.param(False, id='seeded')],
)
@pytest.mark.parametrize(
    argnames='payload',
    argvalues=[
        pytest.param(b'{ "a": 1, }', id='bad-json'),
        pytest.param(b'{ "\xff\xfe": 1 }', id='undecodable-bytes'),
    ],
)
@pytest.mark.usefixtures('_stub_download')
def test_update_config_reports_malformed_target_json(
    tmp_path: pathlib.Path,
    staged: bool,
    payload: bytes,
) -> None:
    """A malformed existing ``.obsidian`` JSON names the file instead of a bare error.

    The target is user-editable, so a hand-edit or truncated write must
    surface a diagnosable message rather than an undiagnosable JSON
    error; bytes no UTF-8 decoder reads are corruption too, and would
    otherwise escape as a bare decode error. With no staged ``app.json``
    (a stock install stages none) the merge loop never reads the vault's
    file, so the seed step is the first to parse it and must surface the
    same message.
    """
    wiki = Wiki(tmp_path)
    wiki.init()

    # the vault's app.json is hand-corrupted, with or without a staged copy
    # for the merge loop to read first
    config_dir = tmp_path / '.wiki' / 'obsidian'
    if staged:
        (config_dir / 'app.json').write_text(json.dumps({'a': 1}), encoding='utf-8')
    obsidian_dir = tmp_path / '.obsidian'
    obsidian_dir.mkdir(exist_ok=True)
    (obsidian_dir / 'app.json').write_bytes(payload)

    with pytest.raises(ValueError, match=r'\.obsidian/app\.json'):
        wiki.update_config()


@pytest.mark.parametrize(
    argnames='payload',
    argvalues=[
        pytest.param(b'[ "a", ]', id='bad-json'),
        pytest.param(b'["\xff\xfe"]', id='undecodable-bytes'),
    ],
)
@pytest.mark.usefixtures('_stub_download')
def test_update_config_reports_malformed_enabled_list(
    tmp_path: pathlib.Path,
    payload: bytes,
) -> None:
    """A malformed vault ``community-plugins.json`` names the file at the enable step.

    With no staged ``community-plugins.json`` the merge loop never reads
    the vault's list, so the enable step is the first to parse the
    user-edited file and must surface the same diagnosable message,
    for bytes no UTF-8 decoder reads as much as for bad JSON.
    """
    wiki = Wiki(tmp_path)
    wiki.init()

    # the staged list is gone, and the vault's own list is hand-corrupted
    (tmp_path / '.wiki' / 'obsidian' / 'community-plugins.json').unlink()
    obsidian_dir = tmp_path / '.obsidian'
    obsidian_dir.mkdir(exist_ok=True)
    (obsidian_dir / 'community-plugins.json').write_bytes(payload)

    with pytest.raises(ValueError, match=r'\.obsidian/community-plugins\.json'):
        wiki.update_config()


# ------ OFFLINE_MODE


@pytest.mark.parametrize(
    argnames=('value', 'offline'),
    argvalues=[
        ('true', True),
        ('TRUE', True),
        (' true ', True),
        ('false', False),
        ('', False),
    ],
)
def test_update_config_offline_mode(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    value: str,
    offline: bool,
) -> None:
    """``OFFLINE_MODE`` skips the download only for truthy values."""
    wiki = Wiki(tmp_path)
    wiki.init()

    # record whether the download boundary is reached
    reached = []

    def download(self: Wiki, url: str, target: pathlib.Path) -> None:
        """Record the call and write marker bytes."""
        reached.append(url)
        target.write_bytes(b'CODE')

    monkeypatch.setattr(Wiki, '_download', download)
    monkeypatch.setenv(OFFLINE_MODE, value)

    wiki.update_config()
    assert (not reached) == offline


@pytest.mark.parametrize('value', ['1', '0', 'maybe'])
def test_update_config_rejects_bad_offline_mode(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    value: str,
) -> None:
    """An unrecognized ``OFFLINE_MODE`` value is rejected."""
    wiki = Wiki(tmp_path)
    wiki.init()
    monkeypatch.setenv(OFFLINE_MODE, value)
    with pytest.raises(ValueError, match='OFFLINE_MODE'):
        wiki.update_config()


def test_init_rejects_bad_offline_mode_before_scaffolding(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A bad ``OFFLINE_MODE`` aborts ``init`` before writing anything.

    ``init`` scaffolds the wiki that ``update_config`` configures next, so a
    value ``update_config`` would reject must fail up front rather than strand
    a half-built wiki (root index written, ``.obsidian`` missing) that the
    re-init guard then refuses to finish.
    """
    root = tmp_path / 'wiki'
    monkeypatch.setenv(OFFLINE_MODE, 'maybe')

    # init raises and leaves no scaffolding behind
    wiki = Wiki(root)
    with pytest.raises(ValueError, match='OFFLINE_MODE'):
        wiki.init()
    assert not root.exists()
