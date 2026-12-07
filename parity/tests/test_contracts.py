"""Test the ``parity.contracts`` module.

The checks run on real wheels in the ``contracts`` job, which builds them
first. This module carries what that job cannot show: that a check reports
the wheel that breaks its contract. The wheel here is a stand-in that holds
a script where the real one holds a binary, and it is installed by the real
installer into real venvs. The ``pipx``, ``upgrade`` and ``lock`` checks fetch
pipx, v1's packages and a Rust toolchain, so only that job runs them. The
checks of the command line build v1's wheel too, which fetches its build
backend: here a stand-in that runs v1's command line takes the place of each
wheel.
"""

from __future__ import annotations

import base64
import dataclasses
import hashlib
import json
import pathlib
import stat
import sys
import zipfile
from typing import Any

import pytest

from parity import __main__ as cli, contracts, oracle, ported, side

from .conftest import RECORDED, VERSION, _git, _needs_git, _wheel, _workspace

__all__ = [
    'test_wheel_that_keeps_the_contracts_shows_only_that_its_wiki_is_a_script',
    'test_wheel_that_breaks_a_contract_is_reported_by_its_checks',
    'test_wheel_that_holds_no_wiki_is_reported_by_each_check_that_runs_it',
    'test_run_that_would_check_nothing_is_refused',
    'test_command_line_of_v1_keeps_its_contracts_in_either_place',
    'test_command_line_that_breaks_a_contract_is_reported_by_its_checks',
    'test_check_of_the_command_line_waits_on_a_command_v1_takes',
    'test_contracts_command_holds_a_wheel_to_the_checkout',
]

pytestmark = _needs_git

# the checks that install a built file and nothing else: the others fetch
# pipx, v1's packages or a Rust toolchain
_CHECKS = (
    'name',
    'version',
    'native',
    'venv',
    'symlink',
    'space',
    'pip',
    'user',
    'target',
    'tool',
    'run',
    'sdist',
)
# the checks among them that hold the wheel's ``wiki`` to be a working one,
# each where another installer puts it
_WORKING = {'venv', 'symlink', 'space', 'pip', 'user', 'target', 'tool', 'run'}
# the one finding of a stand-in that keeps every contract it can
_SCRIPT = contracts.Finding(
    'native',
    "the wheel's wiki is a script that an interpreter runs",
)
# the checks of the command line that are built: each runs only commands the
# committed list ports
_COMMAND_LINE = (
    'lint-exit',
    'update-exit',
    'lint-json',
    'excluded',
    'encloses',
    'path',
    'subtree',
    'config-dir',
)
# the checks of the command line whose commands the committed list leaves to
# v1, each with the command lines it waits on
_WAITING = {
    'init-settings': ['init --quiet --settings'],
    'config-path': ['config --path'],
    'offline': ['init', 'config'],
    'driver': ['init', 'config'],
    'attributes': ['init', 'config'],
}
# a ``wiki`` that runs v1's command line as the oracle side does, with what a
# case doctors in its arguments before the run and in its outcome after it
_FORWARD = """#!{python}
import os, subprocess, sys
args = sys.argv[1:]
{before}
done = subprocess.run([*{argv!r}, *args], capture_output=True)
stdout, stderr, code = done.stdout, done.stderr, done.returncode
{after}
sys.stdout.buffer.write(stdout)
sys.stderr.buffer.write(stderr)
sys.exit(code)
"""


def _package(
    folder: pathlib.Path,
    engine: side.Side,
    *,
    sdist_build: str = '',
    **doctored: Any,
) -> contracts.Package:
    """Return a committed checkout and its stand-in wheel as a package.

    The venvs are made from the oracle side's interpreter, so no check
    fetches one. The sdist is a stand-in wheel too, so no check builds from
    source: its ``wiki`` carries the build id ``sdist_build``, and a build
    of the real sdist carries none.
    """
    repo = _workspace(folder)
    named = oracle.load()
    return contracts.Package(
        wheel=_wheel(folder / 'dist', repo, **doctored),
        sdist=_wheel(folder / 'sdist', repo, build=sdist_build),
        repo=repo,
        commit=_git(repo, 'rev-parse', 'HEAD'),
        version=VERSION,
        python=engine.argv[0],
        v1=named.commit,
        v1_version=named.version,
        v1_constraints=named.builds['oracle'].constraints,
    )


def _forwarding(
    folder: pathlib.Path,
    engine: side.Side,
    *,
    before: str = '',
    after: str = '',
) -> pathlib.Path:
    """Write a stand-in wheel whose ``wiki`` runs v1's command line and return it.

    ``before`` is Python that doctors ``args`` before the run, and ``after``
    Python that doctors ``stdout``, ``stderr`` and ``code`` after it.
    """
    script = _FORWARD.format(
        python=sys.executable,
        argv=engine.argv,
        before=before,
        after=after,
    )
    stem = f'plasma_wiki-{RECORDED}'
    files = {
        f'{stem}.data/scripts/wiki': script,
        f'{stem}.dist-info/METADATA': (
            f'Metadata-Version: 2.4\nName: plasma-wiki\nVersion: {RECORDED}\n'
        ),
        f'{stem}.dist-info/WHEEL': (
            'Wheel-Version: 1.0\nGenerator: stand-in\nRoot-Is-Purelib: false\n'
            'Tag: py3-none-any\n'
        ),
    }
    # the list an installer holds every file of the wheel to
    rows = []
    for path, text in files.items():
        digest = hashlib.sha256(text.encode('utf-8')).digest()
        encoded = base64.urlsafe_b64encode(digest).rstrip(b'=').decode('ascii')
        rows.append(f'{path},sha256={encoded},{len(text.encode("utf-8"))}')
    listing = f'{stem}.dist-info/RECORD'
    files[listing] = '\n'.join([*rows, f'{listing},,']) + '\n'
    folder.mkdir(parents=True)
    wheel = folder / f'{stem}-py3-none-any.whl'
    with zipfile.ZipFile(wheel, 'w') as archive:
        for path, text in files.items():
            item = zipfile.ZipInfo(path)
            # a regular file that anyone may run: pip takes the mode whole
            item.external_attr = (stat.S_IFREG | 0o755) << 16
            archive.writestr(item, text)
    return wheel


def _forwarded(
    folder: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
    *,
    doctored: str = '',
    before: str = '',
    after: str = '',
) -> contracts.Package:
    """Return a package whose wheel and v1's wheel each run v1's command line.

    The wheel named ``doctored``, ``wheel`` or ``v1``, runs it doctored by
    ``before`` and ``after``, as :func:`_forwarding` takes them. v1's wheel
    takes the place of the one a run builds from the oracle commit.
    """
    wheels = {}
    for name in ('wheel', 'v1'):
        changes = {'before': before, 'after': after} if name == doctored else {}
        wheels[name] = _forwarding(folder / 'forward' / name, engine, **changes)
    monkeypatch.setattr(contracts, '_v1_wheel', lambda host: wheels['v1'])
    package = _package(folder, engine)
    return dataclasses.replace(package, wheel=wheels['wheel'])


def test_wheel_that_keeps_the_contracts_shows_only_that_its_wiki_is_a_script(
    tmp_path: pathlib.Path,
    engine: side.Side,
) -> None:
    """A wheel is held to its checkout, and a script in it is told from a binary.

    The stand-in is found under the distribution name, prints the
    manifest's version in Cargo's spelling, proves the commit of the
    checkout on every command, and writes the skills the commit holds: in a
    venv, through a link in another folder, in a venv whose path holds a
    space, and where pip, an install for the user, an install into a
    folder, ``uv tool install`` and ``uv run --with`` each put it. The
    stand-in for a build of the sdist does the same with no
    build id. So every check passes but the one that holds the installed
    ``wiki`` to be a binary, and the report names each check that ran. A
    settings file of uv's above the work folder, which no uv satisfies,
    changes nothing: the scratch host reads none.
    """
    (tmp_path / 'uv.toml').write_text(
        'required-version = "==0.0.1"\n', encoding='utf-8'
    )
    package = _package(tmp_path, engine)
    result = contracts.run(package, work=tmp_path / 'work', checks=_CHECKS)
    assert result.findings == (_SCRIPT,)
    assert [row['name'] for row in result.report['checks']] == list(_CHECKS)
    assert (result.report['commit'], result.report['version']) == (
        package.commit,
        VERSION,
    )
    # every check installs into a place of its own, and keeps what was
    # printed: `uv run` installs as it runs, and `pip` makes its venv first
    logs = {f'{name}/install.txt' for name in _CHECKS if name != 'run'}
    assert sorted(result.logs) == sorted(logs | {'pip/venv.txt'})


@pytest.mark.parametrize(
    argnames=('doctored', 'checks', 'detail'),
    argvalues=[
        (
            {'name': 'plasma-wiki-fork'},
            {'name'},
            "names its distribution 'plasma-wiki-fork'",
        ),
        (
            {'prints': '2.0.0.dev1'},
            {'version'} | _WORKING,
            f'not the bare {VERSION!r}',
        ),
        (
            {'version': '2.0.0.dev2'},
            {'version'},
            'is not the version 2.0.0.dev2 of the wheel',
        ),
        (
            {'build': '0' * 40},
            _WORKING,
            'left no identity record',
        ),
        (
            {'skills': {'wiki/SKILL.md': 'Another skill.\n'}},
            _WORKING,
            "unlike wiki/skills at 'wiki/SKILL.md'",
        ),
        (
            {'skills': {'wiki/SKILL.md': 'The skill.\n', 'wiki/more.md': 'More.\n'}},
            _WORKING,
            "unlike wiki/skills at 'wiki/more.md'",
        ),
        (
            {'sdist_build': '0' * 40},
            {'sdist'},
            'left no identity record',
        ),
    ],
    ids=['name', 'spelling', 'version', 'commit', 'skill', 'added skill', 'sdist'],
)
def test_wheel_that_breaks_a_contract_is_reported_by_its_checks(
    tmp_path: pathlib.Path,
    engine: side.Side,
    doctored: dict[str, Any],
    checks: set[str],
    detail: str,
) -> None:
    """Each contract a wheel breaks is a finding of the checks that hold it.

    A wheel under another distribution name; a ``--version`` that prints the
    spelling an installer normalizes the version to, where the manifest
    states Cargo's; a wheel that states another version than its binary
    prints; a binary built at another commit; a skill whose text is not the
    commit's; a skill file the commit does not hold; and a build of the
    sdist that carries a build id. Every other check still passes, so a
    finding names the contract that broke.
    """
    package = _package(tmp_path, engine, **doctored)
    result = contracts.run(package, work=tmp_path / 'work', checks=_CHECKS)
    found = set(result.findings) - {_SCRIPT}
    assert {finding.check for finding in found} == checks
    assert {finding.check for finding in found if detail in finding.detail} == checks


def test_wheel_that_holds_no_wiki_is_reported_by_each_check_that_runs_it(
    tmp_path: pathlib.Path,
    engine: side.Side,
) -> None:
    """A wheel that installs no ``wiki`` is a finding, and the run goes on.

    The check of the binary reports that the wheel holds none, and each
    check that runs the installed ``wiki`` reports that it does not start.
    ``uv tool install`` refuses a wheel that holds no command, which is
    that check's finding, and ``uv run --with`` finds no ``wiki`` to run.
    The checks after them still run: the distribution is found by its name,
    and the stand-in for the sdist works.
    """
    package = _package(tmp_path, engine, wiki=False)
    result = contracts.run(package, work=tmp_path / 'work', checks=_CHECKS)
    found: dict[str, list[str]] = {}
    for finding in result.findings:
        found.setdefault(finding.check, []).append(finding.detail)
    assert found.pop('native') == ['the wheel holds no wiki among its scripts']
    assert found.pop('tool')[0].startswith('install failed')
    assert f'not the bare {VERSION!r}' in found.pop('run')[0]
    assert set(found) == {'version'} | _WORKING - {'tool', 'run'}
    assert all(
        detail.startswith('wiki does not start: ')
        for details in found.values()
        for detail in details
    )
    assert [row['name'] for row in result.report['checks']] == list(_CHECKS)


@pytest.mark.parametrize(
    argnames=('broken', 'message'),
    argvalues=[
        ('exists', 'exists'),
        ('repository', 'inside the repository'),
        ('wheel', 'is no file'),
        ('uv', 'need uv on PATH'),
    ],
)
def test_run_that_would_check_nothing_is_refused(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
    broken: str,
    message: str,
) -> None:
    """A run that cannot check the wheel is refused before it makes anything.

    A work folder that exists, or that lies inside a repository, where a
    build would read files that are not the run's own; a wheel that is no
    file; and a caller with no uv to install with.
    """
    package = _package(tmp_path / 'package', engine)
    work = tmp_path / 'outer' / 'work'
    if broken == 'exists':
        work.mkdir(parents=True)
    elif broken == 'repository':
        (work.parent / '.git').mkdir(parents=True)
    elif broken == 'wheel':
        package.wheel.unlink()
    elif broken == 'uv':
        monkeypatch.setenv('PATH', '/usr/bin:/bin')
    held = sorted(tmp_path.rglob('*'))
    with pytest.raises(ValueError, match=message):
        contracts.run(package, work=work, checks=_CHECKS)
    assert sorted(tmp_path.rglob('*')) == held


def test_command_line_of_v1_keeps_its_contracts_in_either_place(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
) -> None:
    """v1's command line keeps every contract of the command line.

    It runs in the wheel's place and in that of v1's wheel, so each check
    of the command line holds both to its contract and finds nothing. The
    checks that run commands no engine has ported yet wait: they find
    nothing, and the report names what each waits on.
    """
    package = _forwarded(tmp_path, monkeypatch, engine)
    checks = (*_COMMAND_LINE, *_WAITING)
    result = contracts.run(package, work=tmp_path / 'work', checks=checks)
    assert result.findings == ()
    waits = {row['name']: row['waits'] for row in result.report['checks']}
    assert waits == {**{name: [] for name in _COMMAND_LINE}, **_WAITING}
    assert not any((tmp_path / 'work' / name).exists() for name in _WAITING)


@pytest.mark.parametrize(
    argnames=('doctored', 'before', 'after', 'checks'),
    argvalues=[
        (
            'wheel',
            '',
            'code = 0 if code == 1 else code',
            {'lint-exit', 'update-exit', 'lint-json', 'subtree'},
        ),
        (
            'wheel',
            '',
            'code = 1 if code == 2 else code',
            {'lint-exit', 'update-exit', 'excluded', 'encloses', 'config-dir'},
        ),
        (
            'wheel',
            '',
            "stderr = stderr.replace(b'Error: ', b'error: ')",
            {'lint-exit', 'update-exit', 'excluded', 'encloses'},
        ),
        (
            'wheel',
            '',
            "stderr = stderr.replace(b'not found: ', b'not found:\\n')",
            {'lint-exit', 'update-exit'},
        ),
        (
            'wheel',
            '',
            "stdout, stderr, code = b'', b'Error: broken\\n', 2",
            set(_COMMAND_LINE),
        ),
        (
            'wheel',
            '',
            "stdout = stdout.replace(b'{', b'{\"files\": [], ', 1)",
            {'lint-json'},
        ),
        (
            'wheel',
            '',
            'stdout = stdout.replace(b\'"note"\', b\'"issue"\')',
            {'lint-json'},
        ),
        (
            'wheel',
            '',
            'stdout = stdout.replace(b\'"text":\', b\'"message":\')',
            {'lint-json'},
        ),
        (
            'wheel',
            '',
            'stdout = stdout.replace(b\'"notes": 1\', b\'"notes": 2\')',
            {'lint-json'},
        ),
        (
            'wheel',
            '',
            "stdout = stdout.replace(b'link_stale', b'stale_link')",
            {'lint-json'},
        ),
        (
            'wheel',
            '',
            "stderr = stderr.replace(b'excluded directory', b'excluded folder')",
            {'excluded'},
        ),
        (
            'wheel',
            '',
            'stderr = stderr.replace(b"\'drafts\' (", b"\'drafts\'(")',
            {'excluded'},
        ),
        (
            'wheel',
            '',
            "stderr = stderr.replace(b'; run the command', b', run the command')",
            {'encloses'},
        ),
        (
            'wheel',
            "args = args[:1] if '--path' in args else args",
            '',
            {'path'},
        ),
        (
            'wheel',
            "args = [arg for arg in args if not arg.startswith('--path=')]",
            '',
            {'path'},
        ),
        (
            'wheel',
            "args = [arg for arg in args if arg != 'guides']",
            '',
            {'subtree'},
        ),
        (
            'wheel',
            "if '--check' in args and 'guides' in args: args.remove('guides')",
            '',
            {'subtree'},
        ),
        (
            'wheel',
            "os.environ.pop('WIKI_CONFIG_DIR', None)",
            '',
            {'config-dir'},
        ),
        (
            'wheel',
            "os.environ.setdefault('WIKI_CONFIG_DIR', os.path.abspath('../.wiki'))",
            '',
            {'config-dir'},
        ),
        (
            'v1',
            '',
            "stdout = stdout.replace(b'link_stale', b'stale_link')",
            {'lint-json'},
        ),
    ],
    ids=[
        'exit',
        'error exit',
        'error',
        'error lines',
        'fails alike',
        'document',
        'severity',
        'text',
        'summary',
        'kind',
        'excluded',
        'pattern',
        'encloses',
        'path DIR',
        'path=DIR',
        'subtree',
        'check subtree',
        'config dir',
        'config home',
        'v1',
    ],
)
def test_command_line_that_breaks_a_contract_is_reported_by_its_checks(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
    doctored: str,
    before: str,
    after: str,
    checks: set[str],
) -> None:
    """Each contract a command line breaks is a finding of the checks that hold it.

    A ``lint`` or ``update --check`` that exits 0 where it finds something;
    a command error that exits 1, that does not open with ``Error:`` or
    that takes two lines; a ``wiki`` that fails every command alike; a
    ``lint --json`` document with a fourth key, with a note of the
    severity ``issue``, an entry with no ``text``, a summary that miscounts
    or a stale link under another kind; each stderr phrase in other words
    around its path, and the line of a folder a pattern excludes with no
    space after the name; a ``--path DIR`` or a ``--path=DIR`` that is not
    read; a folder's name that ``lint`` or only ``update --check`` does not
    read; a ``WIKI_CONFIG_DIR`` that does not reach the command; and a
    config home that defaults to the ``.wiki`` of the folder above. A
    contract v1 breaks is a finding as much as one the wheel breaks, of the
    side that breaks it. Every other check still passes, so a finding names
    the contract that broke.
    """
    package = _forwarded(
        folder=tmp_path,
        monkeypatch=monkeypatch,
        engine=engine,
        doctored=doctored,
        before=before,
        after=after,
    )
    result = contracts.run(package, work=tmp_path / 'work', checks=_COMMAND_LINE)
    assert {finding.check for finding in result.findings} == checks
    sides = {finding.detail.partition(': ')[0] for finding in result.findings}
    assert sides == {doctored}


@pytest.mark.parametrize(
    argnames=('commands', 'waits', 'details'),
    argvalues=[
        (
            ['--version', 'read'],
            {
                'lint-json': ['lint --json'],
                'subtree': ['lint', 'update --check'],
                'offline': ['init', 'config'],
            },
            {},
        ),
        (
            ['lint', 'update'],
            {'lint-json': [], 'subtree': [], 'offline': ['init', 'config']},
            {},
        ),
        (
            ['lint', 'update --check', 'init', 'config'],
            {'lint-json': [], 'subtree': [], 'offline': []},
            {'offline': 'not built'},
        ),
    ],
    ids=['nothing ported', 'update ported whole', 'init and config ported'],
)
def test_check_of_the_command_line_waits_on_a_command_v1_takes(
    tmp_path: pathlib.Path,
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
    commands: list[str],
    waits: dict[str, list[str]],
    details: dict[str, str],
) -> None:
    """A check of the command line runs once the ported list takes its commands.

    While the list leaves one of them to v1 the check waits, finds nothing
    and makes nothing. A check of ``update --check`` runs whether the list
    ports the flag or the whole command. A check whose commands are all
    ported and that is not built is a finding: it cannot pass unbuilt.
    """
    listed = tmp_path / 'ported.toml'
    listed.write_text(f'commands = {json.dumps(commands)}\n', encoding='utf-8')
    monkeypatch.setattr(ported, 'PATH', listed)
    package = _forwarded(tmp_path, monkeypatch, engine)
    work = tmp_path / 'work'
    result = contracts.run(package, work=work, checks=tuple(waits))
    assert {row['name']: row['waits'] for row in result.report['checks']} == waits
    found = {finding.check: finding.detail for finding in result.findings}
    assert set(found) == set(details)
    assert all(details[name] in found[name] for name in details)
    assert not any((work / name).exists() for name, held in waits.items() if held)


def test_contracts_command_holds_a_wheel_to_the_checkout(
    tmp_path: pathlib.Path,
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    engine: side.Side,
) -> None:
    """The command reads what a wheel must be from the checkout, and exits by it.

    A wheel of the checkout's commit passes its checks: the command exits
    0, prints each check, writes the result file and removes its work
    folder. After one more commit the same wheel is a build of something
    else: the command exits 1, prints the finding, and keeps the work
    folder and what the installer printed. An edit of a source file that is
    not committed is printed and recorded, because a wheel built over it
    would carry the commit all the same. A check that waits on a command no
    engine has ported is printed as waiting, with what it waits on, and is
    no finding. And a check named twice is refused before anything is
    installed.
    """
    # a checkout, as the oracle file's own, with venvs of the oracle side's
    # interpreter so no check fetches one
    repo = _workspace(tmp_path)
    named = oracle.load()
    build = dataclasses.replace(named.builds['oracle'], python=engine.argv[0])
    held = dataclasses.replace(
        named, repo=repo, builds={**named.builds, 'oracle': build}
    )
    monkeypatch.setattr(oracle, 'load', lambda: held)
    wheel = _wheel(tmp_path / 'dist', repo)
    sdist = tmp_path / 'sdist.tar.gz'
    sdist.write_bytes(b'')
    work = tmp_path / 'work'
    out = tmp_path / 'out'
    argv = ['contracts', '--wheel', f'{wheel}', '--sdist', f'{sdist}']
    argv += ['--check', 'name', '--check', 'venv', '--check', 'offline']
    # the wheel is a build of the commit
    assert cli.main([*argv, '--work', f'{work}', '--out', f'{out}']) == 0
    lines = capsys.readouterr().out.splitlines()
    waiting = [
        'contracts: offline: waiting on init, config',
        'contracts: waiting on a command that is not ported: offline',
        'contracts: 3 checks: 0 failed',
    ]
    assert lines[-3:] == waiting
    document = json.loads((out / 'contracts.json').read_text(encoding='utf-8'))
    assert [row['name'] for row in document['checks']] == ['name', 'venv', 'offline']
    assert (document['commit'], document['dirty']) == (
        _git(repo, 'rev-parse', 'HEAD'),
        [],
    )
    assert not (work / 'contracts').exists()
    # the checkout moves on and a source file is edited: the wheel is no
    # build of the commit, and a new one would hide the edit
    _git(repo, 'commit', '-q', '--allow-empty', '-m', 'later')
    edited = 'crates/wiki-cli/src/lib.rs'
    (repo / edited).write_text('// the crate, edited\n', encoding='utf-8')
    out = tmp_path / 'out-later'
    assert cli.main([*argv, '--work', f'{work}', '--out', f'{out}']) == 1
    lines = capsys.readouterr().out.splitlines()
    assert f'contracts: the checkout differs from HEAD at {edited}' in lines
    assert any(line.startswith('contracts: venv: FAILED') for line in lines)
    assert lines[-2] == 'contracts: 3 checks: 1 failed'
    assert lines[-1].startswith('  venv: a command left no identity record')
    document = json.loads((out / 'contracts.json').read_text(encoding='utf-8'))
    assert document['dirty'] == [edited]
    assert (out / 'contracts' / 'name' / 'install.txt').is_file()
    assert (work / 'contracts' / 'venv' / 'venv').is_dir()
    # a check named twice
    out = tmp_path / 'out-twice'
    with pytest.raises(SystemExit) as raised:
        cli.main([*argv, '--check', 'venv', '--work', f'{work}', '--out', f'{out}'])
    assert raised.value.code == 2
    assert "--check names 'venv' twice" in capsys.readouterr().err
    assert not out.exists()
