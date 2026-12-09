"""Functions for the contracts: what the built package keeps for whoever installs it.

The tool reaches a host as a package: by a pin of a release or of a commit
of the repository, under a distribution name that is looked up, with a
version that ``wiki --version`` prints, and as the ``wiki`` an installer
puts beside the interpreter. No run of two engines on one tree shows any of
that. Each check here installs the wheel, the sdist or a commit pin the way
an installer does, on a scratch host that holds no Rust, and holds the
``wiki`` it gets to the checkout the files are built from.

The command line is a contract too: exit codes, the shape of
``lint --json``, two phrases of stderr, flags and variables. A check of
the command line holds the ``wiki`` of the wheel and the ``wiki`` of v1's
wheel to one of them, each on a small wiki the check writes, and waits
while the list of ported commands leaves a command it runs to v1.
"""

from __future__ import annotations

import dataclasses
import email
import email.message
import io
import json
import os
import pathlib
import shutil
import subprocess
import tarfile
import time
import tomllib
import zipfile
from collections.abc import Callable, Mapping, Sequence
from typing import Any, Optional

from packaging.version import InvalidVersion, Version

from . import binary, oracle, ported, side
from .side import Side

__all__ = []

#: the distribution name, which a pin and a lookup both use
NAME = 'plasma-wiki'
#: the checks of :func:`run`, in the order they run
CHECKS = (
    'name',
    'version',
    'native',
    'venv',
    'symlink',
    'space',
    'pip',
    'user',
    'target',
    'pipx',
    'tool',
    'run',
    'sdist',
    'upgrade',
    'lock',
    'lint-exit',
    'update-exit',
    'lint-json',
    'excluded',
    'encloses',
    'path',
    'subtree',
    'config-dir',
    'init-settings',
    'config-path',
    'offline',
    'driver',
    'attributes',
)

# the v1 side whose interpreter every venv takes, and whose pins v1 is
# installed with
_SIDE = 'oracle'
# the workspace's manifest, which states the version the binary prints
_MANIFEST = 'Cargo.toml'
# the folder of the skills the binary embeds, relative to the checkout
_SKILLS = 'wiki/skills'
# the folder of each agent's skills, below the project `install --project`
# is run in
_AGENTS = ('.claude/skills', '.agents/skills')
# the tools of the caller that the scratch host holds
_TOOLS = ('uv', 'git')
# the folders after the tools' own on the scratch host's PATH
_SYSTEM_PATH = ('/usr/bin', '/bin', '/usr/sbin', '/sbin')
# what a host that builds Rust has on its PATH
_CARGO = 'cargo'
# the variables that send an installer, an interpreter or a Rust toolchain to
# a folder of the user's, each with its folder below the scratch home
_HOMES = {
    'PYTHONUSERBASE': 'userbase',
    'PYENV_ROOT': 'pyenv',
    'PIPX_HOME': 'pipx',
    'PIPX_BIN_DIR': 'pipx-bin',
    'CARGO_HOME': 'cargo',
    'RUSTUP_HOME': 'rustup',
    'UV_CACHE_DIR': 'uv-cache',
    'UV_TOOL_DIR': 'uv-tools',
    'UV_TOOL_BIN_DIR': 'uv-tools-bin',
}
# the locale of the scratch host: a UTF-8 locale macOS and Linux both ship
_LANG = 'C.UTF-8'
# the installers the upgrade runs with: uv, and the pip of the venv
_INSTALLERS = ('uv', 'pip')
# the file that pins every package of the venv pipx runs from
_PIPX = pathlib.Path(__file__).with_name('constraints') / 'pipx.txt'
# prints the interpreter a venv is made from, which lies outside every venv
_BASE = 'import sys\nprint(sys._base_executable)'
# the project that pins a commit: it builds nothing of its own
_PROJECT = """\
[project]
name = "pinned"
version = "0"
requires-python = ">=3.11"
dependencies = ["{name}"]

[tool.uv.sources]
{name} = {{ git = "{url}", rev = "{commit}" }}
"""
# prints the version an interpreter finds a distribution installed at
_LOOKUP = (
    'import importlib.metadata, sys\nprint(importlib.metadata.version(sys.argv[1]))'
)
# how a script that an interpreter runs starts
_SHEBANG = b'#!'
# the folder of the installers' output, below the work folder
_LOGS = 'logs'
# seconds one command of an installer may run -- one that runs this long has hung
_TIMEOUT = 3_600
# how many lines of an installer's output a finding quotes
_TAIL = 20
# the command lines each check of the command line runs, as the ported list
# reads a call: a check waits while the list leaves one of them to v1
_COMMANDS = {
    'lint-exit': (('lint',),),
    'update-exit': (('update', '--check'),),
    'lint-json': (('lint', '--json'),),
    'excluded': (('lint',),),
    'encloses': (('lint',),),
    'path': (('lint', '--path'),),
    'subtree': (('lint',), ('update', '--check')),
    'config-dir': (('lint',),),
    'init-settings': (('init', '--quiet', '--settings'),),
    'config-path': (('config', '--path'),),
    'offline': (('init',), ('config',)),
    'driver': (('init',), ('config',)),
    'attributes': (('init',), ('config',)),
}
# the folder below the work folder of what the checks share: v1's wheel
_SHARED = 'shared'
# the two sides each check of the command line holds to its contract
_WHEEL = 'wheel'
_V1 = 'v1'
# the small converged wiki a check of the command line writes, by the path of
# each file below its root, whose folder is named as its index names it
_ROOT = 'wiki'
_FIXTURE = {
    '.wiki/settings.json': '{}\n',
    '_index.md': (
        '---\nname: wiki\ndesc: A small wiki.\ncreated: 2026-01-02T03:04:05Z\n'
        'updated: 2026-01-02T03:04:05Z\n---\n\n# wiki\n\n'
        '[[alpha|alpha]]: The first page.\n\n'
        '[[guides/_index|guides/]]: The guides.\n\n***\n\nThe pages.\n'
    ),
    'alpha.md': (
        '---\nname: alpha\ndesc: The first page.\ncreated: 2026-01-02T03:04:05Z\n'
        'updated: 2026-01-02T03:04:05Z\n---\n\n# alpha\n\nSee [[guides/setup]].\n'
    ),
    'guides/_index.md': (
        '---\nname: guides\ndesc: The guides.\ncreated: 2026-01-02T03:04:05Z\n'
        'updated: 2026-01-02T03:04:05Z\n---\n\n# guides\n\n[[_index|..]]\n\n'
        '[[guides/setup|setup]]: Setting up.\n\n***\n\nHow to.\n'
    ),
    'guides/setup.md': (
        '---\nname: guides/setup\ndesc: Setting up.\n'
        'created: 2026-01-02T03:04:05Z\nupdated: 2026-01-02T03:04:05Z\n---\n\n'
        '# guides/setup\n\nRun it.\n'
    ),
}
# a page of the root that no index lists and that has no stamps: a change
# that is pending, and an issue
_PENDING = {'gamma.md': '---\ndesc: The third page.\n---\n\n# gamma\n\nText.\n'}
# the first page with a link to a page the wiki does not hold: a stale link
_STALE = {'alpha.md': _FIXTURE['alpha.md'].replace(']].', ']] and [[missing]].')}
# the settings that make the stale link an issue
_STRICT = {'.wiki/settings.json': '{\n  "lint": {\n    "strict": true\n  }\n}\n'}
# a dot folder, which every wiki excludes, and a folder the settings exclude
# by a pattern, each with a page
_EXCLUDED = {
    '.wiki/settings.json': '{\n  "exclude": {\n    "patterns": ["drafts"]\n  }\n}\n',
    '.drafts/note.md': 'A note.\n',
    'drafts/note.md': 'A note.\n',
}
# an index that declares no root, in the folder that holds the wiki's root
_OUTER = '---\ndesc: The folder above.\n---\n\n# above\n\n***\n'
# a folder below the wiki, and a name that names no folder of it
_SUBTREE = 'guides'
_ABSENT = 'absent'
# the variable that names the user's config home, and the settings file of
# the trust store that lives there
_CONFIG_DIR = 'WIKI_CONFIG_DIR'
_STORE = '{\n  "trusted": {}\n}\n'
# the phrases of stderr, around the path each names
_ERROR = 'Error: '
_EXCLUDED_PHRASE = 'Path is inside an excluded directory: '
_ENCLOSES_PHRASE = (
    'Path encloses the wiki at: {path}; run the command from that declared root.'
)


@dataclasses.dataclass(frozen=True)
class Package:
    """The built files of one commit, and what its checkout states of them.

    Attributes:
        wheel: The wheel, built for this host.
        sdist: The sdist.
        repo: The checkout both are built from, which a commit pin names.
        commit: The commit the checkout is at: the build id of the wheel's
            binary.
        version: The version the workspace's manifest states, in Cargo's
            spelling.
        python: What every venv is made from: a version, which uv fetches,
            or the path of an interpreter.
        v1: The commit v1's wheel is built at.
        v1_version: What ``wiki --version`` prints at that commit.
        v1_constraints: The file that pins every package v1 is installed
            with.

    """

    wheel: pathlib.Path
    sdist: pathlib.Path
    repo: pathlib.Path
    commit: str
    version: str
    python: str
    v1: str
    v1_version: str
    v1_constraints: pathlib.Path


@dataclasses.dataclass(frozen=True, order=True)
class Finding:
    """One way a check does not hold.

    Attributes:
        check: A name of :data:`CHECKS`.
        detail: What the check found, as one line.

    """

    check: str
    detail: str


@dataclasses.dataclass(frozen=True)
class Result:
    """What one run of the checks found.

    Attributes:
        findings: Every way a check does not hold.
        report: The run as JSON data: the files, what the checkout states
            of them, and each check with its findings and its seconds.
        logs: What each command of an installer printed, by a file name
            that carries the check.

    """

    findings: tuple[Finding, ...]
    report: Mapping[str, Any]
    logs: Mapping[str, bytes]


def load(wheel: pathlib.Path, sdist: pathlib.Path) -> Package:
    """Return the package of this checkout, with ``wheel`` and ``sdist`` as its files.

    What the files must be is read from the checkout and not from them: the
    version its manifest states and the commit it is at. So a wheel of
    another commit, or under another version, fails the checks. v1 is the
    oracle commit, under the oracle side's interpreter and pins.
    """
    named = oracle.load()
    build = named.builds[_SIDE]
    manifest = (named.repo / _MANIFEST).read_text(encoding='utf-8')
    return Package(
        wheel=wheel.resolve(),
        sdist=sdist.resolve(),
        repo=named.repo,
        commit=oracle._git(['rev-parse', 'HEAD'], cwd=named.repo),
        version=tomllib.loads(manifest)['workspace']['package']['version'],
        python=build.python,
        v1=named.commit,
        v1_version=named.version,
        v1_constraints=build.constraints,
    )


def validate(work: pathlib.Path) -> None:
    """Refuse a work folder that :func:`run` cannot use; make nothing.

    Raises:
        ValueError: If ``work`` lies inside a repository (the build of
            v1's wheel asks git which of its source files the repository
            ignores), or if ``work`` exists.

    """
    for parent in work.resolve().parents:
        if os.path.lexists(parent / '.git'):
            raise ValueError(
                f'Work folder {work} lies inside the repository {parent};'
                f' choose one outside it.'
            )
    if os.path.lexists(work):
        raise ValueError(f'Work folder {work} exists; the harness makes it new.')


def run(
    package: Package,
    *,
    work: pathlib.Path,
    checks: Sequence[str] = CHECKS,
) -> Result:
    """Run the checks on ``package`` and return what they found.

    Every installer and every ``wiki`` runs on a scratch host below
    ``work``: a home of its own, with every folder an installer or a
    toolchain keeps for a user below it, and a ``PATH`` of the system's
    folders and the two tools the checks call. Nothing of the caller's
    environment is inherited, uv reads no settings file, and the host holds
    no ``cargo``: a build there is the build of a host with no Rust.

    A check of the command line whose command lines the list of ported
    commands does not all take waits: it runs nothing and finds nothing.

    Args:
        package: The built files, from :func:`load`.
        work: New folder for the scratch host, the venvs and the projects.
        checks: The checks to run, of :data:`CHECKS`.

    Returns:
        The findings, the report and the installers' output.

    Raises:
        ValueError: If :func:`validate` refuses ``work``, if the wheel or
            the sdist is no file, if the caller's ``PATH`` holds no uv or
            no git, if a system folder holds a ``cargo``, or if
            :func:`parity.ported.load` refuses the list of ported commands.
        RuntimeError: If a step that is no part of a check fails: a venv
            that cannot be made, or v1's wheel that cannot be built.

    """
    validate(work)
    entries = ported.load()
    for path in (package.wheel, package.sdist):
        if not path.is_file():
            raise ValueError(f'{path} is no file.')
    tools = {name: shutil.which(name) for name in _TOOLS}
    missing = [name for name, path in tools.items() if path is None]
    if missing:
        raise ValueError(f'The checks need {missing[0]} on PATH.')
    cargo = shutil.which(_CARGO, path=os.pathsep.join(_SYSTEM_PATH))
    if cargo is not None:
        raise ValueError(
            f'The scratch host must hold no Rust, and {cargo} is on its PATH.'
        )
    # make the scratch host: its tools by links, so nothing else that lies
    # in a tool's folder is on the PATH
    home = work / 'home'
    links = work / 'bin'
    for folder in (home, links):
        folder.mkdir(parents=True)
    for name, path in tools.items():
        (links / name).symlink_to(f'{path}')
    (home / '.gitconfig').write_bytes(b'')
    env = {
        'PATH': os.pathsep.join([f'{links}', *_SYSTEM_PATH]),
        'HOME': f'{home}',
        'GIT_CONFIG_GLOBAL': f'{home / ".gitconfig"}',
        'GIT_CONFIG_NOSYSTEM': '1',
        # NOTE: uv reads a settings file from every folder above the one it
        # runs in, and from the system's own
        'UV_NO_CONFIG': '1',
        # NOTE: a check runs pip and venv of the interpreter the venvs are made
        # from, which may lie outside the work folder, and Python would keep
        # the bytecode of those modules beside them
        'PYTHONDONTWRITEBYTECODE': '1',
        'LANG': _LANG,
    }
    env.update({name: f'{home / folder}' for name, folder in _HOMES.items()})
    skills = _skills(package)
    # run each check, and time it
    table = {
        'name': _check_name,
        'version': _check_version,
        'native': _check_native,
        'venv': _check_venv,
        'symlink': _check_symlink,
        'space': _check_space,
        'pip': _check_pip,
        'user': _check_user,
        'target': _check_target,
        'pipx': _check_pipx,
        'tool': _check_tool,
        'run': _check_run,
        'sdist': _check_sdist,
        'upgrade': _check_upgrade,
        'lock': _check_lock,
        'lint-exit': _check_lint_exit,
        'update-exit': _check_update_exit,
        'lint-json': _check_lint_json,
        'excluded': _check_excluded,
        'encloses': _check_encloses,
        'path': _check_path,
        'subtree': _check_subtree,
        'config-dir': _check_config_dir,
    }
    findings = []
    rows = []
    for name in checks:
        host = _Host(
            package=package,
            work=work,
            env=env,
            uv=f'{links / "uv"}',
            skills=skills,
            check=name,
        )
        started = time.monotonic()
        # a check waits on each command line of its own that v1 still takes
        lines = _COMMANDS.get(name, ())
        waits = [' '.join(line) for line in lines if not ported.takes(entries, line)]
        if waits:
            problems = []
        elif name not in table:
            problems = ['every command it runs is ported, and the check is not built']
        else:
            try:
                problems = table[name](host)
            except _Failed as e:
                problems = [f'{e}']
        row = {
            'name': name,
            'findings': problems,
            'waits': waits,
            'seconds': round(time.monotonic() - started, 1),
        }
        rows.append(row)
        findings.extend(Finding(name, problem) for problem in problems)
    report = {
        'wheel': package.wheel.name,
        'sdist': package.sdist.name,
        'commit': package.commit,
        'version': package.version,
        'python': package.python,
        'v1': {'commit': package.v1, 'version': package.v1_version},
        'checks': rows,
    }
    # a run whose checks called no installer has no output to hand back
    logs = {}
    if (work / _LOGS).is_dir():
        logs = _tree(work / _LOGS)
    return Result(findings=tuple(findings), report=report, logs=logs)


# ------ helper functions


class _Failed(Exception):
    """A command of an installer that failed inside a check: the check's finding."""


@dataclasses.dataclass(frozen=True)
class _Host:
    """The scratch host of a run, as one check sees it.

    Attributes:
        package: The built files under check.
        work: The folder of the run.
        env: The full environment of every command; nothing else is
            inherited.
        uv: The uv of the host.
        skills: The bytes of every skill file the commit holds, by its path
            below the skills folder.
        check: The check that is running, which names its folder below
            ``work`` and the folder of its installers' output.

    """

    package: Package
    work: pathlib.Path
    env: Mapping[str, str]
    uv: str
    skills: Mapping[str, bytes]
    check: str


def _check_name(host: _Host) -> list[str]:
    """Check the distribution name, in the wheel and as an interpreter finds it."""
    problems = []
    metadata = _metadata(host.package.wheel)
    if metadata['Name'] != NAME:
        problems.append(
            f'the wheel names its distribution {metadata["Name"]!r}, not {NAME!r}'
        )
    found = _lookup(host, _installed(host))
    if found != metadata['Version']:
        problems.append(
            f'the interpreter finds {NAME} at {found or "no version"}, and the'
            f' wheel holds {metadata["Version"]}'
        )
    return problems


def _check_version(host: _Host) -> list[str]:
    """Check the bare version: Cargo's spelling, which reads as the wheel's.

    The manifest states the version as Cargo spells it, and the binary
    prints that text. An installer records the wheel under the spelling
    Python normalizes it to, so the two are held equal as versions, not as
    text.
    """
    wiki = _wiki(host, _installed(host) / 'bin' / 'wiki', build=host.package.commit)
    try:
        shown = side.run(wiki, ['--version'], cwd=host.work, env=host.env, notice=False)
    except OSError as e:
        return [f'wiki does not start: {e}']
    problems = _bare(host, shown)
    text = shown.stdout.decode('utf-8', 'replace').removesuffix('\n')
    recorded = _metadata(host.package.wheel)['Version']
    try:
        same = Version(text) == Version(recorded)
    except InvalidVersion:
        same = False
    if not same:
        problems.append(
            f'--version prints {text!r}, which is not the version {recorded}'
            f' of the wheel'
        )
    return problems


def _check_native(host: _Host) -> list[str]:
    """Check that the installed ``wiki`` is the wheel's binary, and no script."""
    held = _binary(host.package.wheel)
    if held is None:
        return ['the wheel holds no wiki among its scripts']
    problems = []
    installed = _installed(host) / 'bin' / 'wiki'
    if installed.is_symlink() or (installed.read_bytes() != held):
        problems.append(f'{installed} is not the file the wheel holds')
    if held.startswith(_SHEBANG):
        problems.append("the wheel's wiki is a script that an interpreter runs")
    return problems


def _check_venv(host: _Host) -> list[str]:
    """Check that the ``wiki`` of a venv works."""
    wiki = _wiki(host, _installed(host) / 'bin' / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_symlink(host: _Host) -> list[str]:
    """Check that the ``wiki`` of a venv works through a link in another folder."""
    link = host.work / host.check / 'elsewhere' / 'wiki'
    link.parent.mkdir(parents=True)
    link.symlink_to(_installed(host) / 'bin' / 'wiki')
    wiki = _wiki(host, link, build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_space(host: _Host) -> list[str]:
    """Check that the ``wiki`` of a venv whose path holds a space works."""
    venv = _installed(host, 'a venv')
    wiki = _wiki(host, venv / 'bin' / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_pip(host: _Host) -> list[str]:
    """Check the ``wiki`` that the pip of a venv installs.

    Python's own ``venv`` module makes the venv, with the pip the
    interpreter ships.
    """
    venv = host.work / host.check / 'venv'
    _tool(host, 'venv', [_interpreter(host), '-m', 'venv', f'{venv}'])
    _install(host, 'install', venv, host.package.wheel, pip=True)
    wiki = _wiki(host, venv / 'bin' / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_user(host: _Host) -> list[str]:
    """Check the ``wiki`` of an install for the user, into no venv.

    pip puts it below the user's base folder, which the scratch host keeps
    below its home.
    """
    # NOTE: an interpreter that uv fetched refuses an install into no venv,
    # the user's folder included, until pip is told to go on
    cmd = [_interpreter(host), '-m', 'pip', 'install', '--user']
    cmd += ['--break-system-packages', f'{host.package.wheel}']
    _tool(host, 'install', cmd)
    base = pathlib.Path(host.env['PYTHONUSERBASE'])
    wiki = _wiki(host, base / 'bin' / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_target(host: _Host) -> list[str]:
    """Check the ``wiki`` of an install into a folder that is no environment."""
    folder = host.work / host.check / 'target'
    cmd = [_interpreter(host), '-m', 'pip', 'install', '--target', f'{folder}']
    _tool(host, 'install', [*cmd, f'{host.package.wheel}'])
    wiki = _wiki(host, folder / 'bin' / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_pipx(host: _Host) -> list[str]:
    """Check the ``wiki`` that pipx links into its folder of commands."""
    venv = _venv(host, host.work / host.check / 'pipx')
    cmd = [host.uv, 'pip', 'install', '--python', f'{venv / "bin" / "python"}']
    _tool(host, 'pipx', [*cmd, '--no-deps', '--requirements', f'{_PIPX}'])
    # NOTE: pipx picks its installer by what the host holds, and its pip
    # backend fetches the newest pip, so the check names the uv backend
    pipx = [f'{venv / "bin" / "pipx"}', 'install', '--backend', 'uv']
    _tool(host, 'install', [*pipx, f'{host.package.wheel}'])
    folder = pathlib.Path(host.env['PIPX_BIN_DIR'])
    wiki = _wiki(host, folder / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_tool(host: _Host) -> list[str]:
    """Check the ``wiki`` that ``uv tool install`` links into its folder of commands."""
    cmd = [host.uv, 'tool', 'install', '--python', host.package.python]
    _tool(host, 'install', [*cmd, f'{host.package.wheel}'])
    folder = pathlib.Path(host.env['UV_TOOL_BIN_DIR'])
    wiki = _wiki(host, folder / 'wiki', build=host.package.commit)
    return _works(host, wiki, 'project')


def _check_run(host: _Host) -> list[str]:
    """Check the ``wiki`` that ``uv run --with`` runs.

    uv installs the wheel into an environment it keeps for the one command,
    and finds ``wiki`` there by its name.
    """
    package = host.package
    # NOTE: over an environment in which a plasma-wiki 1.x is installed, uv
    # copies the ``wiki`` script of that distribution ahead of the wheel's, so
    # the interpreter is the one outside every venv, which holds none
    through = [host.uv, 'run', '--quiet', '--no-project']
    through += ['--python', _interpreter(host), '--with', f'{package.wheel}']
    wiki = _wiki(host, pathlib.Path('wiki'), build=package.commit, through=through)
    return _works(host, wiki, 'project')


def _check_sdist(host: _Host) -> list[str]:
    """Check that an install from the sdist builds a working ``wiki``.

    The build runs outside every checkout, so its binary has no build id.
    """
    venv = _venv(host, host.work / host.check / 'venv')
    _install(host, 'install', venv, host.package.sdist)
    wiki = _wiki(host, venv / 'bin' / 'wiki', build='')
    return _works(host, wiki, 'project')


def _check_upgrade(host: _Host) -> list[str]:
    """Check an upgrade from v1's wheel and a downgrade back, with each installer.

    v1 is a Python package with a console script, and the wheel holds one
    binary under the same name. Each of the three installs must leave the
    ``wiki`` of the version it installed.
    """
    package = host.package
    previous = _shared_wheel(host)
    problems = []
    for installer in _INSTALLERS:
        pip = installer == 'pip'
        venv = _venv(host, host.work / host.check / installer / 'venv', seed=pip)
        v1 = Side(name='v1', argv=(f'{venv / "bin" / "wiki"}',))
        wiki = _wiki(host, venv / 'bin' / 'wiki', build=package.commit)
        found = []
        # install v1, the wheel over it, and v1 over the wheel
        for step in ('v1', 'wheel', 'v1-again'):
            label = f'{installer}/{step}'
            if step == 'wheel':
                _install(host, label, venv, package.wheel, pip=pip)
                found += _works(host, wiki, f'{installer}/project')
                continue
            constraints = package.v1_constraints
            _install(host, label, venv, previous, pip=pip, constraints=constraints)
            try:
                shown = side.run(
                    v1,
                    ['--version'],
                    cwd=host.work,
                    env=host.env,
                    notice=False,
                )
            except OSError as e:
                found.append(f'after {step}, wiki does not start: {e}')
                continue
            expected = (f'{package.v1_version}\n'.encode(), 0)
            if (shown.stdout, shown.code) != expected:
                found.append(
                    f'after {step}, --version prints {shown.stdout!r} and exits'
                    f' {shown.code}'
                )
        problems += [f'{installer}: {problem}' for problem in found]
    return problems


def _check_lock(host: _Host) -> list[str]:
    """Check that a project which pins the commit locks it and builds it.

    The project names the distribution as its one dependency, from the
    repository of the checkout at the checkout's commit. ``uv lock`` must
    record that commit as the source, and ``uv sync --locked`` must build
    it on the scratch host, whose binary then carries the commit as its
    build id: run from the project's venv, and through a link in another
    folder.
    """
    package = host.package
    project = host.work / host.check / 'pinned'
    project.mkdir(parents=True)
    text = _PROJECT.format(name=NAME, url=package.repo.as_uri(), commit=package.commit)
    (project / 'pyproject.toml').write_text(text, encoding='utf-8')
    python = ['--python', package.python]
    _tool(host, 'lock', [host.uv, 'lock', *python], cwd=project)
    lock = tomllib.loads((project / 'uv.lock').read_text(encoding='utf-8'))
    sources = [
        row['source'].get('git', '') for row in lock['package'] if row['name'] == NAME
    ]
    problems = []
    # the fragment of a git source is the commit the lock resolved the pin to
    if [source.rpartition('#')[2] for source in sources] != [package.commit]:
        problems.append(
            f'the lock takes {NAME} from {sources!r}, not from the commit'
            f' {package.commit}'
        )
    _tool(host, 'sync', [host.uv, 'sync', '--locked', *python], cwd=project)
    built = project / '.venv' / 'bin' / 'wiki'
    problems += _works(host, _wiki(host, built, build=package.commit), 'project')
    link = host.work / host.check / 'elsewhere' / 'wiki'
    link.parent.mkdir()
    link.symlink_to(built)
    linked = _works(host, _wiki(host, link, build=package.commit), 'linked')
    return problems + [f'through a link: {problem}' for problem in linked]


def _check_lint_exit(host: _Host) -> list[str]:
    """Check the exit codes of ``lint``: 0 clean, 1 with an issue, 2 on an error."""
    return _both(host, _lint_exit)


def _check_update_exit(host: _Host) -> list[str]:
    """Check the exit codes of ``update --check``: 0, 1 with a change pending, 2."""
    return _both(host, _update_exit)


def _check_lint_json(host: _Host) -> list[str]:
    """Check the document ``lint --json`` prints, and a stale link in it."""
    return _both(host, _lint_json)


def _check_excluded(host: _Host) -> list[str]:
    """Check the error of a name inside an excluded folder, around the name."""
    return _both(host, _excluded)


def _check_encloses(host: _Host) -> list[str]:
    """Check the error of a folder that encloses a wiki, around the wiki's root."""
    return _both(host, _encloses)


def _check_path(host: _Host) -> list[str]:
    """Check that ``--path DIR`` and ``--path=DIR`` both name the wiki's root."""
    return _both(host, _path)


def _check_subtree(host: _Host) -> list[str]:
    """Check that the name of a folder of the wiki scopes a command to it."""
    return _both(host, _subtree)


def _check_config_dir(host: _Host) -> list[str]:
    """Check that the folder whose ``.wiki`` the config home is declares no root."""
    return _both(host, _config_dir)


def _lint_exit(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each way ``lint`` exits otherwise than by its contract."""
    root = _fixture(folder)
    problems = _exits(wiki, ['lint'], root, env, 0, 'on a clean wiki')
    _write(root, _PENDING)
    problems += _exits(wiki, ['lint'], root, env, 1, 'on a wiki with an issue')
    return problems + _error(wiki, ['lint', _ABSENT], root, env)


def _update_exit(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each way ``update --check`` exits otherwise than by its contract."""
    root = _fixture(folder)
    args = ['update', '--check']
    problems = _exits(wiki, args, root, env, 0, 'on a wiki with nothing pending')
    _write(root, _PENDING)
    problems += _exits(wiki, args, root, env, 1, 'on a wiki with a change pending')
    return problems + _error(wiki, [*args, _ABSENT], root, env)


def _lint_json(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each way ``lint --json`` breaks its contract.

    A stale link is a note, which leaves the exit code 0, and under
    ``lint.strict`` an issue, which makes it 1: the kind is the same.
    """
    root = _fixture(folder, _STALE)
    problems = []
    for held, where, code in (({}, 'notes', 0), (_STRICT, 'issues', 1)):
        _write(root, held)
        shown = side.run(wiki, ['lint', '--json'], cwd=root, env=env, notice=False)
        label = 'under lint.strict' if held else 'by default'
        if shown.code != code:
            problems.append(f'{label}, lint --json exits {shown.code}, not {code}')
        found = _document(shown.stdout, where)
        problems += [f'{label}, {problem}' for problem in found]
    return problems


def _excluded(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each way the error of a name inside an excluded folder breaks it.

    The name is printed as Python's ``repr`` gives it. A folder excluded by
    a pattern of the settings adds what excludes it after the name.
    """
    root = _fixture(folder, _EXCLUDED)
    problems = []
    for name in ('.drafts', 'drafts'):
        shown = side.run(wiki, ['lint', name], cwd=root, env=env, notice=False)
        phrase = f'{_ERROR}{_EXCLUDED_PHRASE}{name!r}'
        text = shown.stderr.decode('utf-8', 'replace')
        if name.startswith('.'):
            held = text == f'{phrase}\n'
        else:
            held = text.startswith(f'{phrase} ') and text.endswith('\n')
            held = held and (text.count('\n') == 1)
        if (shown.code != 2) or (not held):
            problems.append(
                f'lint {name} exits {shown.code} and prints {text!r} on stderr,'
                f' not the line {phrase!r} and exit 2'
            )
    return problems


def _encloses(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each way the error of a folder that encloses a wiki breaks its contract.

    The folder holds an index that declares no root, so a command run there
    would take the folder for the root of a wiki that holds another.
    """
    root = _fixture(folder)
    _write(folder, {'_index.md': _OUTER})
    shown = side.run(wiki, ['lint'], cwd=folder, env=env, notice=False)
    line = f'{_ERROR}{_ENCLOSES_PHRASE.format(path=root.resolve())}\n'
    text = shown.stderr.decode('utf-8', 'replace')
    if (shown.code, text) == (2, line):
        return []
    return [
        f'lint run in the folder above the root exits {shown.code} and prints'
        f' {text!r} on stderr, not {line!r} and exit 2'
    ]


def _path(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each spelling of ``--path`` that does not name the wiki's root.

    Run from a folder outside the wiki, each prints and exits as ``lint``
    run at the root does. The folder is not the one that holds the root,
    from which a command finds the wiki below it by its folder's name.
    ``lint`` at the root exits 0, so a ``wiki`` that fails every command
    alike does not pass.
    """
    root = _fixture(folder, _STALE)
    outside = folder / 'outside'
    outside.mkdir()
    at = side.run(wiki, ['lint'], cwd=root, env=env, notice=False)
    problems = []
    if at.code != 0:
        problems.append(f'lint run at the root exits {at.code}, not 0')
    for args in (['lint', '--path', f'{root}'], ['lint', f'--path={root}']):
        shown = side.run(wiki, args, cwd=outside, env=env, notice=False)
        if (shown.stdout, shown.stderr, shown.code) != (at.stdout, at.stderr, at.code):
            command = ' '.join(args)
            problems.append(
                f'{command} run outside the wiki prints {shown.stdout!r} and'
                f' {shown.stderr!r} on stderr and exits {shown.code}, where lint'
                f' run at its root prints {at.stdout!r} and {at.stderr!r} and'
                f' exits {at.code}'
            )
    return problems


def _subtree(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each command that the name of a folder of the wiki does not scope.

    The root holds a pending page and the folder holds none, so each
    command exits 1 on the whole wiki and 0 on the folder.
    """
    root = _fixture(folder, _PENDING)
    problems = []
    for args in (['lint'], ['update', '--check']):
        whole = side.run(wiki, args, cwd=root, env=env, notice=False)
        scoped = side.run(wiki, [*args, _SUBTREE], cwd=root, env=env, notice=False)
        if (whole.code, scoped.code) != (1, 0):
            command = ' '.join(args)
            problems.append(
                f'{command} exits {whole.code} on a wiki whose root holds a'
                f' pending page, and {command} {_SUBTREE} exits {scoped.code}, not'
                f' 1 and 0'
            )
    return problems


def _config_dir(wiki: Side, folder: pathlib.Path, env: Mapping[str, str]) -> list[str]:
    """Return each way ``WIKI_CONFIG_DIR`` does not exempt its folder from roots.

    A folder that holds the settings file of the trust store is a wiki's
    root to a command run below it, unless the config home is that
    folder's ``.wiki``: then the command finds no wiki, as in a folder no
    wiki encloses.
    """
    store = folder / 'store'
    _write(store, {'.wiki/settings.json': _STORE})
    below = store / 'project'
    plain = folder / 'plain'
    for made in (below, plain):
        made.mkdir(parents=True)
    home = store / '.wiki'
    named = {**env, _CONFIG_DIR: f'{home}'}
    nowhere = side.run(wiki, ['lint'], cwd=plain, env=env, notice=False)
    unset = side.run(wiki, ['lint'], cwd=below, env=env, notice=False)
    exempt = side.run(wiki, ['lint'], cwd=below, env=named, notice=False)
    problems = []
    if nowhere.code != 2:
        problems.append(f'lint where no wiki encloses it exits {nowhere.code}, not 2')
    if unset == nowhere:
        problems.append(
            f'with {_CONFIG_DIR} unset, lint finds no wiki below a folder that'
            f' holds a settings file'
        )
    if exempt != nowhere:
        problems.append(
            f'with {_CONFIG_DIR} naming the .wiki of a folder above, lint prints'
            f' {exempt.stderr!r} on stderr and exits {exempt.code}, not what it'
            f' does where no wiki encloses it'
        )
    return problems


def _works(host: _Host, wiki: Side, label: str) -> list[str]:
    """Return each way the ``wiki`` of the side ``wiki`` is no working one.

    A working ``wiki`` prints the bare version, proves on both commands
    that it is the build the check expects, and writes the skills the
    commit holds into the project it is run in, for each agent.
    """
    project = host.work / host.check / label
    project.mkdir(parents=True)
    try:
        shown = side.run(wiki, ['--version'], cwd=project, env=host.env, notice=False)
        made = side.run(
            wiki,
            ['install', '--project'],
            cwd=project,
            env=host.env,
            notice=False,
        )
    except OSError as e:
        return [f'wiki does not start: {e}']
    problems = _bare(host, shown)
    if made.code != 0:
        error = made.stderr.decode('utf-8', 'replace').strip()
        problems.append(f'install --project exits {made.code}: {error!r}')
    if not (shown.identity and made.identity):
        problems.append(f'a command left no identity record of {dict(wiki.identity)!r}')
    for agent in _AGENTS:
        written = _tree(project / agent)
        differs = sorted(
            name
            for name in set(host.skills) | set(written)
            if host.skills.get(name) != written.get(name)
        )
        if differs:
            problems.append(
                f'install --project leaves {agent} unlike {_SKILLS} at {differs[0]!r}'
            )
    return problems


def _bare(host: _Host, shown: side.Outcome) -> list[str]:
    """Return each way ``shown``, a run of ``--version``, is not the bare version."""
    expected = (f'{host.package.version}\n'.encode(), b'', 0)
    if (shown.stdout, shown.stderr, shown.code) == expected:
        return []
    return [
        f'--version prints {shown.stdout!r} and {shown.stderr!r} on stderr and'
        f' exits {shown.code}, not the bare {host.package.version!r}'
    ]


def _both(
    host: _Host,
    contract: Callable[[Side, pathlib.Path, Mapping[str, str]], list[str]],
) -> list[str]:
    """Hold the ``wiki`` of the wheel and the ``wiki`` of v1 to ``contract``.

    ``contract`` takes a side, a new folder for the wikis it writes and the
    environment, and returns each way the side breaks it. A way v1 breaks
    it is a finding as much as a way the wheel does: the contract is v1's.

    Raises:
        RuntimeError: If uv cannot make a venv, or v1's wheel cannot be
            built.
        _Failed: If an installer fails.

    """
    installed = _installed(host) / 'bin' / 'wiki'
    wikis = {
        _WHEEL: _wiki(host, installed, build=host.package.commit),
        _V1: _v1(host),
    }
    problems = []
    for label, wiki in wikis.items():
        folder = host.work / host.check / 'trees' / label
        folder.mkdir(parents=True)
        try:
            found = contract(wiki, folder, host.env)
        except OSError as e:
            found = [f'wiki does not start: {e}']
        problems += [f'{label}: {problem}' for problem in found]
    return problems


def _v1(host: _Host) -> Side:
    """Install v1's wheel into a venv of the check's own, and return its ``wiki``.

    The wheel is built once in a run, below the folder of what the checks
    share, and installed under the constraints file of the ``oracle`` side.

    Raises:
        RuntimeError: If uv cannot make the venv, or the wheel cannot be
            built.
        _Failed: If the installer fails.

    """
    package = host.package
    wheel = _shared_wheel(host)
    venv = _venv(host, host.work / host.check / _V1)
    constraints = package.v1_constraints
    _install(host, 'v1-install', venv, wheel, constraints=constraints)
    installed = venv / 'bin' / 'wiki'
    return Side(name=_V1, argv=(f'{installed}',))


def _shared_wheel(host: _Host) -> pathlib.Path:
    """Return v1's wheel, built once in a run below the folder the checks share.

    Raises:
        RuntimeError: If git cannot hand out the commit, or if the build
            fails.

    """
    built = sorted((host.work / _SHARED / 'v1' / 'dist').glob('*.whl'))
    if built:
        (wheel,) = built
        return wheel
    return _v1_wheel(dataclasses.replace(host, check=_SHARED))


def _fixture(
    folder: pathlib.Path,
    *changes: Mapping[str, str],
) -> pathlib.Path:
    """Write the small wiki below ``folder``, with each of ``changes`` over it.

    Returns:
        The wiki's root.

    """
    root = folder / _ROOT
    _write(root, _FIXTURE)
    for change in changes:
        _write(root, change)
    return root


def _write(folder: pathlib.Path, files: Mapping[str, str]) -> None:
    """Write each of ``files`` by its path below ``folder``."""
    for name, text in files.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding='utf-8')


def _exits(
    wiki: Side,
    args: Sequence[str],
    cwd: pathlib.Path,
    env: Mapping[str, str],
    code: int,
    where: str,
) -> list[str]:
    """Return how ``args`` breaks the rule that it exits ``code`` ``where``."""
    shown = side.run(wiki, args, cwd=cwd, env=env, notice=False)
    if shown.code == code:
        return []
    command = ' '.join(args)
    return [f'{command} exits {shown.code} {where}, not {code}']


def _error(
    wiki: Side,
    args: Sequence[str],
    cwd: pathlib.Path,
    env: Mapping[str, str],
) -> list[str]:
    """Return how ``args``, a command error, breaks the rule of a command error.

    A command error exits 2 and prints one line on stderr, ``Error:`` and
    its message.
    """
    shown = side.run(wiki, args, cwd=cwd, env=env, notice=False)
    text = shown.stderr.decode('utf-8', 'replace')
    held = text.startswith(_ERROR) and text.endswith('\n') and (text.count('\n') == 1)
    if (shown.code == 2) and held:
        return []
    command = ' '.join(args)
    return [
        f'{command} exits {shown.code} and prints {text!r} on stderr, not'
        f' one line {_ERROR!r} and its message and exit 2'
    ]


def _document(stdout: bytes, where: str) -> list[str]:
    """Return each way ``stdout`` is not the document of ``lint --json``.

    The document holds ``issues`` and ``notes``, each a list of entries
    that hold a ``severity`` of its own, a ``kind`` and a ``text``, and a
    ``summary`` that counts them. The list ``where`` holds the stale link
    under the kind ``link_stale``.
    """
    try:
        document = json.loads(stdout)
    except ValueError:
        return [f'stdout is no JSON document: {stdout!r}']
    keys = {'issues', 'notes', 'summary'}
    if (not isinstance(document, dict)) or (set(document) != keys):
        return [
            f'the document is {document!r}, not an object of issues, notes and summary'
        ]
    problems = []
    for key, severity in (('issues', 'issue'), ('notes', 'note')):
        entries = document[key]
        if not isinstance(entries, list):
            problems.append(f'{key} is {entries!r}, not a list')
            continue
        for entry in entries:
            fields = entry if isinstance(entry, dict) else {}
            named = all(isinstance(fields.get(name), str) for name in ('kind', 'text'))
            if (fields.get('severity') != severity) or (not named):
                problems.append(
                    f'{key} holds {entry!r}, not an entry with the severity'
                    f' {severity!r}, a kind and a text'
                )
    if problems:
        return problems
    counts = {key: len(document[key]) for key in ('issues', 'notes')}
    summary = document['summary']
    if summary != counts:
        problems.append(f'the summary is {summary!r}, not {counts!r}')
    kinds = [entry['kind'] for entry in document[where]]
    if 'link_stale' not in kinds:
        problems.append(f'{where} holds the kinds {kinds!r}, and no link_stale')
    return problems


def _wiki(
    host: _Host,
    path: pathlib.Path,
    *,
    build: str,
    through: Sequence[str] = (),
) -> Side:
    """Return the ``wiki`` at ``path`` as a side that must prove the build id ``build``.

    ``through`` is a command that runs it, and ``path`` is then the name
    that command finds it by.
    """
    identity = {
        'engine': binary.ENGINE,
        'version': host.package.version,
        'build': build,
    }
    return Side(name=host.check, argv=(*through, f'{path}'), identity=identity)


def _installed(host: _Host, name: str = 'venv') -> pathlib.Path:
    """Make a venv of the check's own, install the wheel into it, and return it.

    Raises:
        RuntimeError: If uv cannot make the venv.
        _Failed: If the installer fails.

    """
    venv = _venv(host, host.work / host.check / name)
    _install(host, 'install', venv, host.package.wheel)
    return venv


def _interpreter(host: _Host) -> str:
    """Return the interpreter the venvs of the host are made from.

    Raises:
        RuntimeError: If uv cannot make the venv that names it.

    """
    venv = _venv(host, host.work / host.check / 'base')
    done = subprocess.run(
        [f'{venv / "bin" / "python"}', '-c', _BASE],
        cwd=host.work,
        env=host.env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.strip()


def _venv(host: _Host, folder: pathlib.Path, *, seed: bool = False) -> pathlib.Path:
    """Make a venv at ``folder``, with a pip of its own if ``seed`` is set.

    Raises:
        RuntimeError: If uv cannot make it.

    """
    cmd = [host.uv, 'venv', '--python', host.package.python]
    if seed:
        cmd.append('--seed')
    _setup(host, [*cmd, f'{folder}'])
    return folder


def _install(
    host: _Host,
    label: str,
    venv: pathlib.Path,
    target: pathlib.Path,
    *,
    pip: bool = False,
    constraints: Optional[pathlib.Path] = None,
) -> None:
    """Install the file ``target`` into ``venv``, with uv or with the venv's pip.

    Raises:
        _Failed: If the installer fails.

    """
    python = f'{venv / "bin" / "python"}'
    if pip:
        cmd = [python, '-m', 'pip', 'install']
    else:
        cmd = [host.uv, 'pip', 'install', '--python', python]
    if constraints is not None:
        cmd += ['-c', f'{constraints}']
    _tool(host, label, [*cmd, f'{target}'])


def _v1_wheel(host: _Host) -> pathlib.Path:
    """Build v1's wheel from its commit as git holds it, and return the file.

    Raises:
        RuntimeError: If git cannot hand out the commit, or if the build
            fails.

    """
    package = host.package
    folder = host.work / host.check / 'v1'
    source = folder / 'source'
    with _archive(package.repo, package.v1) as archive:
        archive.extractall(source, filter='data')
    cmd = [host.uv, 'build', '--wheel', '--python', package.python]
    _setup(host, [*cmd, '--out-dir', f'{folder / "dist"}', f'{source}'])
    (wheel,) = (folder / 'dist').glob('*.whl')
    return wheel


def _tool(
    host: _Host,
    label: str,
    cmd: Sequence[str],
    *,
    cwd: Optional[pathlib.Path] = None,
) -> None:
    """Run one command of an installer on the scratch host and keep what it printed.

    What it printed is written below ``work`` at once, so a run that ends in
    an error leaves it behind.

    Raises:
        _Failed: If the command fails.

    """
    done = subprocess.run(
        cmd,
        cwd=cwd or host.work,
        env=host.env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=_TIMEOUT,
    )
    log = host.work / _LOGS / host.check / f'{label}.txt'
    log.parent.mkdir(parents=True, exist_ok=True)
    log.write_bytes(done.stdout)
    if done.returncode != 0:
        tail = done.stdout.decode('utf-8', 'replace').splitlines()[-_TAIL:]
        raise _Failed(f'{label} failed (exit {done.returncode}): {tail!r}')


def _setup(host: _Host, cmd: Sequence[str]) -> None:
    """Run one uv command that a check needs before it can start.

    Raises:
        RuntimeError: If uv fails.

    """
    done = subprocess.run(
        cmd,
        cwd=host.work,
        env=host.env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        timeout=_TIMEOUT,
    )
    if done.returncode != 0:
        tail = done.stdout.decode('utf-8', 'replace').splitlines()[-_TAIL:]
        raise RuntimeError(f'uv failed (exit {done.returncode}): {tail!r}')


def _lookup(host: _Host, venv: pathlib.Path) -> str:
    """Return the version the interpreter of ``venv`` finds the distribution at.

    Empty when it finds none.
    """
    done = subprocess.run(
        [f'{venv / "bin" / "python"}', '-c', _LOOKUP, NAME],
        cwd=host.work,
        env=host.env,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
    )
    if done.returncode != 0:
        return ''
    return done.stdout.strip()


def _metadata(wheel: pathlib.Path) -> email.message.Message:
    """Return the fields of the metadata file of ``wheel``."""
    with zipfile.ZipFile(wheel) as archive:
        (name,) = (
            item for item in archive.namelist() if item.endswith('.dist-info/METADATA')
        )
        return email.message_from_bytes(archive.read(name))


def _binary(wheel: pathlib.Path) -> Optional[bytes]:
    """Return the ``wiki`` that ``wheel`` holds among its scripts, if it holds one."""
    with zipfile.ZipFile(wheel) as archive:
        names = [
            item for item in archive.namelist() if item.endswith('.data/scripts/wiki')
        ]
        if not names:
            return None
        return archive.read(names[0])


def _skills(package: Package) -> dict[str, bytes]:
    """Return the bytes of every skill file the commit holds, by relative path.

    The files are read from the commit and not from the folder: a file that
    is edited or added there since is in no build of the commit.

    Raises:
        RuntimeError: If git cannot hand out the commit.

    """
    files = {}
    with _archive(package.repo, package.commit, _SKILLS) as archive:
        for member in archive.getmembers():
            held = archive.extractfile(member)
            # a folder of the archive holds no bytes
            if held is not None:
                name = pathlib.PurePosixPath(member.name).relative_to(_SKILLS)
                files[name.as_posix()] = held.read()
    return files


def _archive(repo: pathlib.Path, commit: str, *paths: str) -> tarfile.TarFile:
    """Return the files of ``commit`` in ``repo``, or those below ``paths``, as an archive.

    Raises:
        RuntimeError: If git fails.

    """
    # NOTE: the archive is bytes, and the package's git helper returns text
    done = subprocess.run(
        ['git', '-C', f'{repo}', 'archive', '--format=tar', commit, '--', *paths],
        capture_output=True,
    )
    if done.returncode != 0:
        error = done.stderr.decode('utf-8', 'replace').strip()
        raise RuntimeError(f'git archive failed (exit {done.returncode}): {error!r}')
    return tarfile.open(fileobj=io.BytesIO(done.stdout))


def _tree(folder: pathlib.Path) -> dict[str, bytes]:
    """Return the bytes of every file below ``folder``, by relative path."""
    return {
        path.relative_to(folder).as_posix(): path.read_bytes()
        for path in sorted(folder.rglob('*'))
        if path.is_file()
    }
