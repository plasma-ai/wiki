"""Command-line interface for ``parity``.

usage: python -m parity matrix {--a NAME --b NAME [--registered] | --engine NAME [--doctored]} [--sides FILE] --corpora FILE --work DIR --out DIR
       python -m parity selfcheck --side NAME [--sides FILE] --corpora FILE --work DIR --out DIR
       python -m parity registry --side NAME [--sides FILE] --corpora FILE --work DIR --out DIR
       python -m parity suite [--engine NAME] [--sides FILE] --work DIR --out DIR
       python -m parity replay [--engine NAME] [--sides FILE] [--every-mode] --work DIR --out DIR
       python -m parity argv [--engine NAME] [--sides FILE] --work DIR --out DIR
       python -m parity fixtures [--engine NAME [--doctored]] [--sides FILE] [--every] --work DIR --out DIR
       python -m parity perturb corpus [--engine NAME] [--sides FILE] --corpora FILE [--seed N] --work DIR --out DIR
       python -m parity perturb loop [--engine NAME] [--sides FILE] [--corpora FILE] [--seed N | --fresh N] --work DIR --out DIR
       python -m parity interpreters --corpora FILE --work DIR --out DIR
       python -m parity merges [--engine NAME] [--sides FILE] --corpora FILE [--cache DIR] [--at DIR] [--whole] [--whole-sample N] [--one-thread N] --work DIR --out DIR
       python -m parity gate {full,daily} [--engine NAME] [--sides FILE] --corpora FILE --cache DIR --work DIR --out DIR
       python -m parity daily {--corpora FILE | --rerun FILE --commit COMMIT} [--engine NAME] --repo DIR --cache DIR --work DIR --out FILE
       python -m parity contracts --wheel FILE --sdist FILE [--check NAME] --work DIR --out DIR
       python -m parity mdformat [--engine NAME] [--sides FILE] --corpora FILE --work DIR --out DIR
       python -m parity oracle ensure [--side NAME]
       python -m parity oracle check [--skip NAME]
       python -m parity formatmap
       python -m parity narration
       python -m parity tables [--write]
       python -m parity probe [--engine NAME] [--sides FILE] [--corpora FILE] [--cases N] [--seed N | --fresh] [--requests FILE] [--every] --work DIR --out DIR
       python -m parity container [--commit COMMIT] [--out DIR] COMMAND [ARG ...]
       python -m parity scale --files N [--seed N] --work DIR
       python -m parity syscalls [--write] --work DIR

``matrix`` compares two sides over the matrix; ``selfcheck`` runs one side
against itself, clean and doctored; ``registry`` runs one side against a
stand-in on the fixtures of the registry's classifiers. Each exits 0 when
every result is the expected one, and 1 otherwise. ``matrix --engine`` also
holds v1 against itself under a second hash seed, the self-check's clean
check, and ``--doctored`` adds its doctored checks: a corpus on which one of
them fails proves nothing about the engine, and makes the run exit 2. A run
that would compare
nothing -- no corpus, an unknown corpus, stage or side, one side named
twice, a sides or corpora file of the wrong shape, a ``--now`` no engine
takes, a checkout or a work folder the harness refuses, a side or a
``describe`` command that does not start, a side that does not prove its
identity, a v1 side the oracle rules refuse, a Rust side that is not built
or is older than a file it is built from, a registry file the harness cannot
hold to its classifiers -- exits 2 before it snapshots anything. A side is
one the sides file declares, a v1 side of ``oracle.toml``, or ``rust``: the
binary of a release build of this checkout. A run of the Rust side records
and prints what differs from the commit among the paths a build reads.
``registry --release`` also exits 1 while an entry of the registry is not
ready for a release, or a class of drawn zone file waits on a ruling.

``suite`` runs v1's CLI tests and the terminal table through the dispatcher,
which sends the calls of the ported commands to the side ``--engine`` names
and every other call to v1. It exits 0 when every test passes on the sides
its calls went to and the terminal table shows no difference, and 1
otherwise. It exits 2, before it runs a test, on an unknown side, on an
engine that no ported command would reach, and on a work folder the harness
refuses.

``replay`` runs v1's core and CLI tests under a recorder, then runs each
call they made again as a command line, on the trees the call found. With
no ``--engine`` it replays every call on v1 under two hash seeds, makes the
recorded format calls again and runs its controls; with one it replays the
calls of the ported commands on v1 and on that side. Each call runs in the
output mode that prints the most; ``--every-mode`` also runs each call of
an engine method in every other mode of its command. With no ``--engine``
and no ``--test`` it ends with an account of v1 itself: every test v1
collects has a home, and the kind list gives every notice and issue kind
one. It exits 0 when the sides differ in nothing, v1's command lines do
what the calls did in their tests, no call that is not routed for it runs
on input outside the supported set, and the account holds; it exits 1
otherwise. It exits 2 as ``suite`` does, and on a routing table or a kind
list that breaks its rules.

``argv`` runs each command line of the argv table on v1 and on the side
``--engine`` names, on one small wiki at one path, and compares both
streams, the exit code and the tree each leaves. With no ``--engine`` both
sides are v1, under two hash seeds, and a control then runs the table
against v1 behind a wrapper that runs one command line as another, which
the table must report. It exits 0 when no case differs and the control is
reported, and 1 otherwise. It exits 2, before it runs a case, on an unknown
side, on a table that breaks its rules, and on a work folder the harness
refuses.

``fixtures`` writes the fixture families and runs the matrix, and each
family's own stages, on each. With no ``--engine`` both sides are v1, under
two hash seeds; with one it compares v1 with that side, and with that side
on one thread, and holds v1 against itself as ``matrix`` does, with
``--doctored`` on each family that runs the matrix. A family the file system
of the work folder cannot hold is left out and named. It exits 0 when no
family shows a difference, and 1 otherwise; a family whose clean check or
doctored check fails makes it exit 2. It exits 2, before it writes a family,
on ``--doctored`` with no engine, on an unknown side or
family, on a family named twice, on a tree a second engine refuses, on a
family the file system cannot hold when ``--family`` names it or ``--every``
is given, and on a work folder the harness refuses.

``perturb`` changes trees by a seed, the way hands, tools and merges change
a wiki, and compares the sides on what the changes leave. ``perturb corpus``
perturbs each corpus once, under a fresh seed unless ``--seed`` names one,
and runs the matrix and the perturbation's own stages on it. ``perturb loop``
perturbs small trees once for every seed and runs a short stage in place of
the matrix: the example wiki and the fixture families, or with ``--corpora``
the wiki of each corpus, copied into a repository of its own. Its seeds are
the committed list, the ones ``--seed`` names, or ``--fresh N`` new ones.
Both hold every perturbation to the kinds its operators name, and a run of
every tree holds the kind list to the kinds it shows. With an engine each
tree holds v1 against itself too, as ``matrix`` does. They exit 0 when no
tree shows a difference or a finding, and 1 otherwise, and 2 when a tree
fails that clean check. They exit 2, before a
tree is written, as ``fixtures`` does, on a seed list or a kind list that
breaks its rules, and on a kind list that disagrees with the operators. A
tree that ends in an error under a seed is printed and recorded, the others
run on, and the run then exits 2.

``interpreters`` compares the alt side, v1 under a second interpreter and
its own packages, with the oracle over the matrix on each corpus. Whatever
differs runs once more with the crossed side, the alt side's interpreter
under the oracle's packages, which says whether the interpreter, a package
or both cause it. It also asks both interpreters what they make of every
code point, and reads every name of each wiki for a code point they do not
agree on. It exits 0 when no corpus shows a difference, an excused command
or such a name, and 1 otherwise. It exits 2, before it snapshots anything,
as ``matrix`` does, and on an oracle file whose crossed side does not cross
the other two.

``merges`` replays the merge commits of each corpus's history. On every
side it checks out the first parent of a merge in a repository of its own,
merges the other parents with the side's merge driver, and runs ``update
--check``, ``update`` and ``update --check`` again on each wiki the merged
tree declares. With no ``--engine`` both sides are v1, under two hash seeds;
with one it compares v1 with that side, and with that side on one thread,
which ``--one-thread N`` runs on one merge in N alone. A wiki that a merge
leaves as another merge of the run left it shares that merge's replay.
``--cache`` keeps what v1 did on each merge: a run of v1 alone stores it and
skips the merges the cache holds, and a run with an engine reads v1's part
from it. ``--whole`` replays every command and holds what the cache and the
run held against the replay; ``--whole-sample N`` does so on one merge in N
alone. An entry is keyed on the path its merge ran at,
so the runs that share a cache name one folder with ``--at``. It exits 0 when
no merge shows a difference, and 1 otherwise. It exits 2, before it snapshots a repository,
as ``matrix`` does, on a corpus whose checkout is no repository, and on a
``--commit`` that names no merge of the histories. A merge that ends in an
error is printed and recorded, the others run on, and the run then exits 2.

``gate`` runs a gate: the layers of the harness on the corpora, one after the
other, each a set of the commands above with a work folder, an output folder
and a log of its own. A full gate checks the harness with v1 alone, compares
v1 with an engine if one is named, and ends with the whole merge history; a
daily gate holds the comparison with the engine and the merges the cache does
not hold yet. It records for each layer the seconds on the clock, the
processor seconds of its commands and how many processors that comes to, and
exits 0 when every step did, 1 when a step exited 1 and none ended any other
way, and 2 otherwise. It exits 2, before a step runs, when the engine is the
Rust side and a path its build reads differs from the commit. ``--jobs``
also bounds the threads each step hashes files in.

``daily`` is the daily gate job. In the repository ``--repo`` it fetches the
branch and takes its newest commit on which every workflow of CI passed; it
only reads there, but for the fetch and the registration of its worktree. It
checks that commit out in that worktree of its own below the work root, builds
the binary and the harness's venv there, and builds the oracle. It clones each
corpus checkout into a folder of the day below the work root, which it keeps,
and runs ``gate daily`` with the Rust side on the clones, with the harness of
that commit. ``--rerun`` and ``--commit`` run a stored day again on the build
of another commit, from its clones, at its instant and with its seeds. Each
step and the gate's layers go in the result file ``--out``, with a status:
``passed`` exits 0, ``differences`` 1, ``error`` 2, and ``skipped``, when no
commit passed or another gate holds the gate's work folder, 0; a second check
in a row that finds that folder held ends in ``error``. It exits 2, before a
step runs, on a work root that is no private folder, on a work root, a cache
or a result file that lies in a checkout, on a result file or a day that
exists, on a stored day of another work root or whose corpora are not its
clones, and while another daily job runs.

``contracts`` holds a built wheel and sdist to what the package keeps for
whoever installs it: the distribution name, the bare version, a ``wiki``
that is the wheel's binary and works where an installer puts it, an upgrade
from v1's wheel and back, and a project that pins the commit and builds it.
Every install runs on a scratch host that holds no Rust, and each ``wiki``
is held to the version and the commit of this checkout. It exits 0 when
every check holds, and 1 otherwise. It exits 2, before it installs anything,
on a file that is none, on a check named twice, on a work folder the harness
refuses, on a ``PATH`` with no uv or no git, and on a system folder that
holds a ``cargo``.

Its checks of the command line hold the ``wiki`` of the wheel and the
``wiki`` of v1's wheel to the exit codes, the document of ``lint --json``,
two phrases of stderr, the flags and ``WIKI_CONFIG_DIR``. A check whose
commands the list of ported commands does not all take waits: it prints as
waiting and is no finding. A list of ported commands that cannot be read
exits 2, before anything is installed.

``mdformat`` holds ``update`` and the repository's Markdown formatter to a
fixed point on each corpus: on the snapshot and on the snapshot with every
index deleted, each side runs ``update``, the formatter runs over what it
left, and each side runs ``update`` again on each side's formatted tree.
``update`` may write a file the formatter changed only to restamp it, and
nothing else. With no ``--engine`` both sides are v1, under two hash seeds,
and a control then runs v1 against a copy of itself that undoes the
formatter, which the run must report. It exits 0 when no corpus shows a
difference or a finding and the control is reported, and 1 otherwise. It
exits 2, before it snapshots anything, as ``perturb corpus`` does, on an
engine that leaves ``update`` or ``update --full`` to v1, and on a ``PATH``
with no uv, which makes the formatter's venv.

The registry lists what a second engine may do differently from v1, and two
builds of v1 have nothing registered between them. ``matrix`` therefore
counts a command the registry excuses as a result that is not the expected
one, unless ``--registered`` says side ``b`` is a second engine or
``--engine`` names one.

A side ``--engine`` names in ``matrix``, ``fixtures``, ``perturb`` and
``merges`` holds the ported commands alone, as ``parity/ported.toml`` lists
them: it runs the cases an entry of the list takes, and v1 runs every other
case on that side's own clone. Each prints how many cases of each stage the
engine took, and a stage in which it took none as not compared. They exit 1
on a tree where the engine took no case, and 2, before they write anything,
when the list names no command their cases name.

``oracle ensure`` builds the oracle checkout and the venvs of its sides, and
exits 2 when it refuses a checkout or a venv. ``oracle check`` holds
``oracle.toml`` level with v1 and exits 1 when a check fails.

``formatmap`` holds the format map to v1 at the oracle commit: every function
of the modules the format crate ports has a row, and so has every pattern
text any module of v1 hands to ``re``. It exits 0 when the map covers v1, 1
when it does not, and 2 on a map that breaks its rules.

``narration`` holds the narration table to v1 at the oracle commit: every
call site of v1 that writes to stdout for a ported command has a row that
marks it as product or narration, and every row names such a call site. It
exits 0 when the table holds, 1 when it does not, and 2 on a table that
breaks its rules.

``tables`` holds the character tables of the Rust engine to the interpreter
of the oracle side: the source file the engine compiles, and the file its
tests hold its lookups to. It asks the interpreter what it makes of every
code point, expands the tests' file to the code points it states, and
compares the two at each one; both files must then be the ones the answers
render, byte for byte. It exits 0 when they are and 1 when they are not.
``tables --write`` writes both files from the answers instead. Either exits
2 on a side the oracle rules refuse, and on answers no table can hold.

``probe`` puts each function a probe answers for to the same cases on two
sides: the calls v1's format tests make, cases drawn from a seed, the blocks
and the indexes of the corpora ``--corpora`` names, with ``--pages`` every
page of them too, each character table
over every code point, and each request of the file ``--requests`` names,
one JSON object of a ``name`` and its ``args`` on each line. With no
``--engine`` the second side is v1 under another hash seed; with one it is
that side's own probe, whose list of functions is also held to the format
map, and each pattern of v1 that probe answers for is held to what ``re``
finds with the pattern's text. It exits 0 when no case is answered
differently and the run has no finding, and 1 otherwise; ``--every`` makes a
finding of each function that still waits for the engine on a crate
``parity/ported.toml`` lists, one the engine answers for in full. It exits 2 as
``suite`` does, on a function ``--name`` gives that the second side does not
answer for, on a request of the file that is none or that names a function
the run does not compare, and on ``--every`` with no engine.

``container`` runs a command in the Linux container: a clone of the
repository at ``HEAD``, or at the commit ``--commit`` names, on a file system
that keeps case and bytes. It exits with the exit code of the command, and
with 2 when Docker does not answer or the commit is none.

``scale`` writes a scale fixture, a converged wiki of ``--files`` managed
files drawn from ``--seed`` with invented text and committed, for timing an
engine at sizes no corpus reaches. It compares nothing, and exits 0 once the
checkout is written and 2 on a work folder the harness refuses.

``syscalls`` counts the system calls and child processes of the Rust side's
``lint`` and ``update --check`` under ``strace -c -f``, on the scale fixture
``parity/syscalls.toml`` names, written below ``--work``. It exits 0 when
every count holds to its record, 1 when one moves from it, and 2 when the
side is not built, strace or git is not on the PATH, or a command does not
exit 0. With ``--write`` it records what it counted.

An error of the harness itself prints its traceback and exits 2 as well, so
exit 1 always means that a result is not the expected one.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import contextlib
import dataclasses
import datetime as dt
import functools
import json
import logging
import os
import pathlib
import platform
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import traceback
from collections.abc import Mapping, Sequence
from typing import Any, Optional, Union

from . import (
    argv,
    binary,
    compare,
    config,
    container,
    contracts,
    daily,
    dispatch,
    fixtures,
    formatmap,
    gate,
    homes,
    interpreters,
    kinds,
    manifest,
    mdformat,
    merges,
    narration,
    oracle,
    perturb,
    points,
    ported,
    probe,
    record,
    registry,
    replay,
    routing,
    runner,
    scale,
    selfcheck,
    side,
    snapshot,
    suite,
    syscalls,
    tables,
    terminal,
)
from .classify import Excused
from .compare import Difference
from .matrix import COMMANDS, STAGES
from .oracle import CHECKS
from .runner import Corpus
from .side import Side

__all__ = []

# the instant every side's clock is fixed at, unless the caller names one
_NOW = '2026-09-18T12:34:56Z'
# the one form the engines take WIKI_FREEZE_TIME in: an RFC 3339 date-time
# with a capital T, no leap second and at most six fraction digits
_INSTANT = re.compile(
    r'[0-9]{4}-[0-9]{2}-[0-9]{2}'
    r'T(?:[01][0-9]|2[0-3]):[0-5][0-9]:[0-5][0-9](?:\.[0-9]{1,6})?'
    r'(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])'
)
# the UTC years such an instant may fall in
_YEARS = (1001, 9998)
# what --help prints above the commands, with the exit codes a gate reads
_DESCRIPTION = """\
Run two wiki engines on the same trees and report what they do differently.

matrix, selfcheck, registry, suite, replay, argv, fixtures, perturb,
interpreters, merges, gate, probe and contracts exit 0 when every result is the
expected one, and 1 otherwise. A run that would compare nothing exits 2 with a
message, before it snapshots anything or runs a test. oracle ensure exits 2 when it
refuses a checkout or a venv, and oracle check exits 1 when a check fails.
formatmap exits 1 when the format map does not cover v1, narration exits 1 when
the narration table does not, tables exits 1 when a character table is not what
the oracle's interpreter answers, and scale exits 0 once it has written its
wiki. An error of the harness itself prints its traceback and exits 2.
"""
# the folder of the CLI suite below the work folder, and its result file
_SUITE = 'suite'
# the same for the replay
_REPLAY = 'replay'
# the same for the argv table
_ARGV = 'argv'
# the same for the fixture families, whose result files carry their names
_FIXTURES = 'fixtures'
# the folders of the checkouts and of the runs, below the fixtures' folder
_TREES = 'trees'
_RUNS = 'runs'
# the same for the perturbation, and its two modes
_PERTURB = 'perturb'
_CORPUS = 'corpus'
_LOOP = 'loop'
# the seeds a fresh one is drawn from: every whole number of 32 bits
_SEEDS = 2**32
# the command that compares the alt side with the oracle
_INTERPRETERS = 'interpreters'
# the command that replays the merges of a history, the folder of its
# snapshots and the folder every merge runs in, below its own
_MERGES = 'merges'
_REPOSITORIES = 'repositories'
_AT = 'at'
# the command that runs a gate, and its result file
_GATE = 'gate'
# the command that runs the daily gate job
_DAILY = 'daily'
# the command that holds the format map to v1
_FORMATMAP = 'formatmap'
# the command that holds the narration table to v1
_NARRATION = 'narration'
# the command that holds the character tables to the oracle's interpreter
_TABLES = 'tables'
# the command that compares single functions, its folder below the work
# folder and its result file
_PROBE = 'probe'
# how many cases a run draws for each function, unless the caller says
_CASES = 10_000
# how many differences of one function a run prints, and how much of each;
# the result file holds more of them, whole
_SHOWN = 3
_WIDTH = 400
# the command that runs another in the Linux container
_CONTAINER = 'container'
# the command that checks the contracts of the built files, and its folder
# below the work folder
_CONTRACTS = 'contracts'
# the command that holds update and the Markdown formatter to a fixed point,
# and the folders of its run: the formatter's and the control's
_MDFORMAT = 'mdformat'
_FORMATTER = 'formatter'
_CONTROL = 'control'
# the command that writes a scale fixture
_SCALE = 'scale'
# the command that counts the system calls of the Rust side, and its folder
# below the work folder
_SYSCALLS = 'syscalls'


def main(argv: Optional[Sequence[str]] = None) -> int:
    """Run the harness and return its exit code."""
    # construct parser
    parser = argparse.ArgumentParser(
        prog='python -m parity',
        description=_DESCRIPTION,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    commands = parser.add_subparsers(dest='command', required=True)
    summaries = {
        'matrix': 'Compare two sides over the command matrix.',
        'selfcheck': 'Check the harness with one side, clean and doctored.',
        'registry': 'Check the classifiers of the registry with one side.',
    }
    for name, summary in summaries.items():
        command = commands.add_parser(name, help=summary, description=summary)
        # sides file option
        sides_help = 'TOML file with one table per side, beside the v1 sides.'
        command.add_argument('--sides', type=pathlib.Path, help=sides_help)
        # corpora file option
        corpora_help = 'TOML file with one table per corpus.'
        command.add_argument(
            '--corpora',
            type=pathlib.Path,
            required=True,
            help=corpora_help,
        )
        # corpus label option
        corpus_help = 'Label of a corpus to run on (repeatable; default: every corpus).'
        command.add_argument('--corpus', action='append', help=corpus_help)
        # work folder option
        work_help = 'Folder the harness makes one new folder per corpus in.'
        command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
        # output folder option
        out_help = 'Folder for the result files and the saved streams.'
        command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
        # fixed instant option
        now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
        command.add_argument('--now', type=_instant, default=_NOW, help=now_help)
        if name == 'registry':
            # release flag
            release_help = (
                'Also fail while an entry is not ready for a release, or a class'
                ' of drawn zone file waits on a ruling.'
            )
            command.add_argument('--release', action='store_true', help=release_help)
        else:
            # sample seed option
            seed_help = 'Seed of the matrix sample (default: 0).'
            command.add_argument('--seed', type=int, default=0, help=seed_help)
        if name == 'matrix':
            # reference side option
            a_help = 'Name of the side the other is compared against.'
            command.add_argument('--a', help=a_help)
            # compared side option
            b_help = 'Name of the side compared against the first.'
            command.add_argument('--b', help=b_help)
            # engine name option
            engine_help = (
                'Name of a second engine, in place of --a and --b: it is compared'
                ' against v1 on the cases of the ported commands, and on one thread.'
            )
            command.add_argument('--engine', help=engine_help)
            # second engine flag
            registered_help = 'Pass what the registry excuses: b is a second engine.'
            command.add_argument(
                '--registered',
                action='store_true',
                help=registered_help,
            )
            # stage name option
            stage_help = 'Name of a stage to run (repeatable; default: every stage).'
            command.add_argument(
                '--stage',
                action='append',
                choices=STAGES,
                help=stage_help,
            )
            # keep flag
            keep_help = 'Leave the snapshot and every tree in the work folder.'
            command.add_argument('--keep', action='store_true', help=keep_help)
            # doctored checks flag
            doctored_help = (
                "Also run the self-check's doctored checks, against v1's runs of"
                ' the stages they change (with --engine).'
            )
            command.add_argument('--doctored', action='store_true', help=doctored_help)
        else:
            # side name option
            side_help = 'Name of the side to run against itself or a stand-in.'
            command.add_argument('--side', required=True, help=side_help)
    summaries = {
        _SUITE: "Run v1's CLI tests and the terminal table through the dispatcher.",
        _REPLAY: "Record the calls of v1's tests and replay them as command lines.",
    }
    for name, summary in summaries.items():
        command = commands.add_parser(name, help=summary, description=summary)
        # engine name option
        engine_help = 'Name of the side that takes the calls of the ported commands.'
        command.add_argument('--engine', help=engine_help)
        # sides file option
        sides_help = 'TOML file with one table per side, beside the v1 sides.'
        command.add_argument('--sides', type=pathlib.Path, help=sides_help)
        # work folder option
        work_help = 'Folder the harness makes one new folder in.'
        command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
        # output folder option
        out_help = "Folder for the result file, pytest's output and the saved streams."
        command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
        # test option
        test_help = (
            'A test file or test to run, as pytest names it from the oracle'
            ' checkout (repeatable; default: every test of the command).'
        )
        command.add_argument('--test', action='append', help=test_help)
        # jobs option
        jobs_help = "How many processes run the tests (default: v1's pytest settings)."
        command.add_argument('--jobs', type=int, help=jobs_help)
        if name == _REPLAY:
            # every mode flag
            every_mode_help = (
                'Also replay each call of an engine method in every other output'
                ' mode of its command.'
            )
            command.add_argument(
                '--every-mode',
                action='store_true',
                help=every_mode_help,
            )
    summary = 'Run the command lines of the argv table on v1 and on an engine.'
    command = commands.add_parser(_ARGV, help=summary, description=summary)
    # engine name option
    engine_help = 'Name of the side compared against v1 (default: v1 against itself).'
    command.add_argument('--engine', help=engine_help)
    # sides file option
    sides_help = 'TOML file with one table per side, beside the v1 sides.'
    command.add_argument('--sides', type=pathlib.Path, help=sides_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = 'Folder for the result file and the saved streams.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    summary = 'Write the fixture families and run the matrix on each.'
    command = commands.add_parser(_FIXTURES, help=summary, description=summary)
    # engine name option
    engine_help = 'Name of the side compared against v1 (default: v1 against itself).'
    command.add_argument('--engine', help=engine_help)
    # sides file option
    sides_help = 'TOML file with one table per side, beside the v1 sides.'
    command.add_argument('--sides', type=pathlib.Path, help=sides_help)
    # family name option
    family_help = (
        'Name of a family to run (repeatable; default: every family the file'
        ' system of the work folder can hold).'
    )
    command.add_argument('--family', action='append', help=family_help)
    # every family option
    every_help = 'Refuse a work folder whose file system cannot hold every family.'
    command.add_argument('--every', action='store_true', help=every_help)
    # doctored checks flag
    doctored_help = (
        "Also run the self-check's doctored checks on each family that runs the"
        " matrix, against v1's runs of the stages they change (with --engine)."
    )
    command.add_argument('--doctored', action='store_true', help=doctored_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = 'Folder for the result files and the saved streams.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    # fixed instant option
    now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
    command.add_argument('--now', type=_instant, default=_NOW, help=now_help)
    # sample seed option
    seed_help = 'Seed of the matrix sample (default: 0).'
    command.add_argument('--seed', type=int, default=0, help=seed_help)
    summary = 'Perturb trees by a seed and compare the sides on each.'
    command = commands.add_parser(_PERTURB, help=summary, description=summary)
    modes = command.add_subparsers(dest='mode', required=True)
    summaries = {
        _CORPUS: 'Perturb each corpus once and run the matrix on it.',
        _LOOP: 'Perturb small trees once for every seed and run a short stage on each.',
    }
    for name, summary in summaries.items():
        mode = modes.add_parser(name, help=summary, description=summary)
        # engine name option
        engine_help = (
            'Name of the side compared against v1 (default: v1 against itself).'
        )
        mode.add_argument('--engine', help=engine_help)
        # sides file option
        sides_help = 'TOML file with one table per side, beside the v1 sides.'
        mode.add_argument('--sides', type=pathlib.Path, help=sides_help)
        # corpora file option
        corpora_help = 'TOML file with one table per corpus.'
        if name == _LOOP:
            corpora_help += ' (default: the example wiki and the fixture families)'
        mode.add_argument(
            '--corpora',
            type=pathlib.Path,
            required=name == _CORPUS,
            help=corpora_help,
        )
        # corpus label option
        corpus_help = 'Label of a corpus to run on (repeatable; default: every corpus).'
        mode.add_argument('--corpus', action='append', help=corpus_help)
        # work folder option
        work_help = 'Folder the harness makes one new folder in.'
        mode.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
        # output folder option
        out_help = 'Folder for the result files and the saved streams.'
        mode.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
        # fixed instant option
        now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
        mode.add_argument('--now', type=_instant, default=_NOW, help=now_help)
        if name == _CORPUS:
            # seed option
            seed_help = 'Seed of the perturbation (default: a fresh one).'
            mode.add_argument('--seed', type=_seed, help=seed_help)
        else:
            # tree name option
            family_help = (
                'Name of a tree to run on: hello or a fixture family (repeatable;'
                ' default: every tree the file system of the work folder can hold).'
            )
            mode.add_argument('--family', action='append', help=family_help)
            # every tree option
            every_help = (
                'Refuse a work folder whose file system cannot hold every tree.'
            )
            mode.add_argument('--every', action='store_true', help=every_help)
            # seed option
            seed_help = 'A seed to run (repeatable; default: the committed list).'
            mode.add_argument('--seed', type=_seed, action='append', help=seed_help)
            # fresh seeds option
            fresh_help = 'How many fresh seeds to run in place of the committed list.'
            mode.add_argument('--fresh', type=int, help=fresh_help)
            # jobs option
            jobs_help = 'How many trees are run at once (default: one per processor).'
            mode.add_argument('--jobs', type=int, help=jobs_help)
    summary = 'Compare the alt side with the oracle, and read the names.'
    command = commands.add_parser(_INTERPRETERS, help=summary, description=summary)
    # corpora file option
    corpora_help = 'TOML file with one table per corpus.'
    command.add_argument(
        '--corpora',
        type=pathlib.Path,
        required=True,
        help=corpora_help,
    )
    # corpus label option
    corpus_help = 'Label of a corpus to run on (repeatable; default: every corpus).'
    command.add_argument('--corpus', action='append', help=corpus_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder per corpus in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = 'Folder for the result files and the saved streams.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    # fixed instant option
    now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
    command.add_argument('--now', type=_instant, default=_NOW, help=now_help)
    # sample seed option
    seed_help = 'Seed of the matrix sample (default: 0).'
    command.add_argument('--seed', type=int, default=0, help=seed_help)
    summary = "Replay the merges of each corpus's history and compare the sides."
    command = commands.add_parser(_MERGES, help=summary, description=summary)
    # engine name option
    engine_help = 'Name of the side compared against v1 (default: v1 against itself).'
    command.add_argument('--engine', help=engine_help)
    # sides file option
    sides_help = 'TOML file with one table per side, beside the v1 sides.'
    command.add_argument('--sides', type=pathlib.Path, help=sides_help)
    # corpora file option
    corpora_help = 'TOML file with one table per corpus.'
    command.add_argument(
        '--corpora',
        type=pathlib.Path,
        required=True,
        help=corpora_help,
    )
    # corpus label option
    corpus_help = 'Label of a corpus to run on (repeatable; default: every corpus).'
    command.add_argument('--corpus', action='append', help=corpus_help)
    # cache folder option
    cache_help = (
        'Folder that keeps what v1 did on each merge: a merge it holds is not'
        ' replayed on v1 again (default: no cache).'
    )
    command.add_argument('--cache', type=pathlib.Path, help=cache_help)
    # new merges flag
    new_help = 'Replay only the merges the cache does not hold yet.'
    command.add_argument('--new', action='store_true', help=new_help)
    # sample option
    sample_help = 'Replay the fixed sample: one merge in N, chosen by its commit.'
    command.add_argument('--sample', type=int, help=sample_help)
    # whole replay flag
    whole_help = (
        'Replay every command of every merge, and compare what the cache and'
        ' the run held of it with the replay.'
    )
    command.add_argument('--whole', action='store_true', help=whole_help)
    # whole sample option
    whole_sample_help = (
        'Replay the merges of the fixed sample whole, as --whole replays every'
        ' merge: one merge in N.'
    )
    command.add_argument('--whole-sample', type=int, help=whole_sample_help)
    # one thread option
    thread_help = (
        'Run the engine on one thread on the merges of the fixed sample alone:'
        ' one merge in N (default: on every merge).'
    )
    command.add_argument('--one-thread', type=int, help=thread_help)
    # commit option
    commit_help = 'A merge commit to replay (repeatable; default: every merge).'
    command.add_argument('--commit', action='append', help=commit_help)
    # jobs option
    jobs_help = 'How many merges are replayed at once (default: one per processor).'
    command.add_argument('--jobs', type=int, help=jobs_help)
    # merge folder option
    at_help = (
        'New folder every merge is replayed in, each below its commit: the runs'
        ' that share a cache name the same one (default: <work>/merges/at).'
    )
    command.add_argument('--at', type=pathlib.Path, help=at_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = 'Folder for the result files and the saved streams.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    # fixed instant option
    now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
    command.add_argument('--now', type=_instant, default=_NOW, help=now_help)
    summary = 'Run a gate: the layers of the harness on the corpora, each timed.'
    command = commands.add_parser(_GATE, help=summary, description=summary)
    # gate argument
    kind_help = (
        'The gate: full checks the harness with v1 alone and holds every'
        ' layer; daily holds the comparison with an engine and the new merges.'
    )
    command.add_argument('kind', choices=(gate.FULL, gate.DAILY), help=kind_help)
    # engine name option
    engine_help = (
        'Name of the side compared against v1 (default: none, and the layers'
        ' that compare two engines are left out).'
    )
    command.add_argument('--engine', help=engine_help)
    # sides file option
    sides_help = 'TOML file with one table per side, beside the v1 sides.'
    command.add_argument('--sides', type=pathlib.Path, help=sides_help)
    # corpora file option
    corpora_help = 'TOML file with one table per corpus.'
    command.add_argument(
        '--corpora',
        type=pathlib.Path,
        required=True,
        help=corpora_help,
    )
    # corpus label option
    corpus_help = 'Label of a corpus to run on (repeatable; default: every corpus).'
    command.add_argument('--corpus', action='append', help=corpus_help)
    # loop corpus option
    loop_help = (
        'Label of a corpus whose wiki the loop of fresh seeds runs on'
        ' (repeatable; default: none, and a full gate runs no loop).'
    )
    command.add_argument('--loop', action='append', default=[], help=loop_help)
    # fresh seeds option
    fresh_help = (
        'How many fresh seeds the loop runs on each of its wikis (default: 200).'
    )
    command.add_argument('--fresh', type=int, default=200, help=fresh_help)
    # sample option
    sample_help = (
        'The fixed sample of merges: a full gate replays it whole on v1 and'
        ' holds the cache against it, and an engine replays it whole and runs'
        ' on one thread there: one merge in N (default: 20).'
    )
    command.add_argument('--sample', type=int, default=20, help=sample_help)
    # cache folder option
    cache_help = 'Folder that keeps what v1 did on each merge.'
    command.add_argument('--cache', type=pathlib.Path, required=True, help=cache_help)
    # jobs option
    jobs_help = (
        'How many steps of a layer run at once, and how many trees or merges'
        " a step runs at once (default: every step, and each command's own)."
    )
    command.add_argument('--jobs', type=int, help=jobs_help)
    # work folder option
    work_help = 'New folder each step makes its work folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = "Folder for the result file, and each step's results and log."
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    # fixed instant option
    now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
    command.add_argument('--now', type=_instant, help=now_help)
    summary = 'Run the daily gate job, or a stored day again on another build.'
    command = commands.add_parser(_DAILY, help=summary, description=summary)
    # repository option
    repo_help = (
        'Repository the job fetches, reads CI in and registers its worktree in;'
        ' no build or gate runs in it.'
    )
    command.add_argument('--repo', type=pathlib.Path, required=True, help=repo_help)
    # corpora file option
    corpora_help = 'TOML file with one table per corpus, whose checkouts a day clones.'
    command.add_argument('--corpora', type=pathlib.Path, help=corpora_help)
    # stored day option
    rerun_help = 'Result file of a stored day to run again from its clones.'
    command.add_argument('--rerun', type=pathlib.Path, help=rerun_help)
    # commit option
    commit_help = 'Commit whose build runs the stored day again.'
    command.add_argument('--commit', help=commit_help)
    # engine name option
    engine_help = 'Name of the side compared against v1: the Rust side (default).'
    command.add_argument(
        '--engine',
        choices=(binary.NAME,),
        default=binary.NAME,
        help=engine_help,
    )
    # cache folder option
    cache_help = 'Folder that keeps what v1 did on each merge.'
    command.add_argument('--cache', type=pathlib.Path, required=True, help=cache_help)
    # jobs option
    jobs_help = (
        'How many steps of a layer run at once, and how many trees or merges'
        " a step runs at once (default: every step, and each command's own)."
    )
    command.add_argument('--jobs', type=int, help=jobs_help)
    # work root option
    work_help = (
        "Private folder that holds the job's worktree, each day's clones and"
        " results, and the gate's work folder."
    )
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # result file option
    out_help = 'Result file of the day; its name without the suffix names the day.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    summary = 'Build the oracle checkout, or hold oracle.toml level with v1.'
    command = commands.add_parser('oracle', help=summary, description=summary)
    actions = command.add_subparsers(dest='action', required=True)
    summary = 'Build the oracle checkout and the venvs of its sides.'
    action = actions.add_parser('ensure', help=summary, description=summary)
    # side name option
    side_help = 'Name of a v1 side to build (repeatable; default: every side).'
    action.add_argument('--side', action='append', help=side_help)
    summary = 'Check that oracle.toml is level with v1.'
    action = actions.add_parser('check', help=summary, description=summary)
    # skipped check option
    skip_help = 'Name of a check to leave out (repeatable).'
    action.add_argument(
        '--skip',
        action='append',
        choices=CHECKS,
        default=[],
        help=skip_help,
    )
    summary = 'Hold the format map to v1 at the oracle commit.'
    commands.add_parser(_FORMATMAP, help=summary, description=summary)
    summary = 'Hold the narration table to v1 at the oracle commit.'
    commands.add_parser(_NARRATION, help=summary, description=summary)
    summary = "Hold the character tables to the oracle's interpreter."
    command = commands.add_parser(_TABLES, help=summary, description=summary)
    # write flag
    write_help = 'Write the tables from the interpreter instead of checking them.'
    command.add_argument('--write', action='store_true', help=write_help)
    summary = 'Put the functions a probe answers for to the same cases on two sides.'
    command = commands.add_parser(_PROBE, help=summary, description=summary)
    # engine name option
    engine_help = 'Name of the side compared against v1 (default: v1 against itself).'
    command.add_argument('--engine', help=engine_help)
    # sides file option
    sides_help = 'TOML file with one table per side, beside the v1 sides.'
    command.add_argument('--sides', type=pathlib.Path, help=sides_help)
    # corpora file option
    corpora_help = 'TOML file with one table per corpus (default: no corpus).'
    command.add_argument('--corpora', type=pathlib.Path, help=corpora_help)
    # corpus label option
    corpus_help = 'Label of a corpus to read (repeatable; default: every corpus).'
    command.add_argument('--corpus', action='append', help=corpus_help)
    # pages flag
    pages_help = (
        "Read every page of the corpora too, for the functions that take a page's"
        ' text (default: the indexes alone).'
    )
    command.add_argument('--pages', action='store_true', help=pages_help)
    # function name option
    name_help = (
        'Name of a function to compare, as the probe answers for it (repeatable;'
        ' default: every function).'
    )
    command.add_argument('--name', action='append', help=name_help)
    # case count option
    cases_help = f'How many cases are drawn for each function (default: {_CASES}).'
    command.add_argument('--cases', type=_seed, default=_CASES, help=cases_help)
    # seed option
    seed_help = 'Seed the cases are drawn from (default: 0).'
    command.add_argument('--seed', type=_seed, help=seed_help)
    # fresh seed option
    fresh_help = 'Draw the cases from a fresh seed.'
    command.add_argument('--fresh', action='store_true', help=fresh_help)
    # requests file option
    requests_help = (
        'JSON Lines file of requests, each put to both sides besides the other cases.'
    )
    command.add_argument('--requests', type=pathlib.Path, help=requests_help)
    # every function option
    every_help = (
        'Fail while a function or a pattern the format map names, or a test'
        ' routed to the probe, waits for the engine on a crate the list of'
        ' ported crates names.'
    )
    command.add_argument('--every', action='store_true', help=every_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = 'Folder for the result file.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    summary = 'Run a command in the Linux container, in a clone of the repository.'
    command = commands.add_parser(_CONTAINER, help=summary, description=summary)
    # commit option
    commit_help = 'Commit the clone is checked out at (default: HEAD).'
    command.add_argument('--commit', help=commit_help)
    # output folder option
    out_help = 'Folder of the host that the container writes as /out.'
    command.add_argument('--out', type=pathlib.Path, help=out_help)
    # command argument
    argv_help = "The command and its arguments, run from the clone's root."
    command.add_argument('argv', nargs=argparse.REMAINDER, help=argv_help)
    summary = 'Check what a built wheel and sdist keep for whoever installs them.'
    command = commands.add_parser(_CONTRACTS, help=summary, description=summary)
    # wheel file option
    wheel_help = 'The wheel of this checkout, built for this host.'
    command.add_argument('--wheel', type=pathlib.Path, required=True, help=wheel_help)
    # sdist file option
    sdist_help = 'The sdist of this checkout.'
    command.add_argument('--sdist', type=pathlib.Path, required=True, help=sdist_help)
    # check name option
    check_help = 'Name of a check to run (repeatable; default: every check).'
    command.add_argument(
        '--check',
        action='append',
        choices=contracts.CHECKS,
        help=check_help,
    )
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = "Folder for the result file and the installers' output."
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    summary = "Hold update and the repository's Markdown formatter to a fixed point."
    command = commands.add_parser(_MDFORMAT, help=summary, description=summary)
    # engine name option
    engine_help = 'Name of the side compared against v1 (default: v1 against itself).'
    command.add_argument('--engine', help=engine_help)
    # sides file option
    sides_help = 'TOML file with one table per side, beside the v1 sides.'
    command.add_argument('--sides', type=pathlib.Path, help=sides_help)
    # corpora file option
    corpora_help = 'TOML file with one table per corpus.'
    command.add_argument(
        '--corpora',
        type=pathlib.Path,
        required=True,
        help=corpora_help,
    )
    # corpus label option
    corpus_help = 'Label of a corpus to run on (repeatable; default: every corpus).'
    command.add_argument('--corpus', action='append', help=corpus_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # output folder option
    out_help = 'Folder for the result files and the saved streams.'
    command.add_argument('--out', type=pathlib.Path, required=True, help=out_help)
    # fixed instant option
    now_help = f'RFC 3339 instant every side runs at (default: {_NOW}).'
    command.add_argument('--now', type=_instant, default=_NOW, help=now_help)
    summary = 'Write a converged wiki of a given size, for timing an engine.'
    command = commands.add_parser(_SCALE, help=summary, description=summary)
    # file count option
    files_help = 'How many managed files the wiki holds, its indexes among them.'
    command.add_argument('--files', type=_seed, required=True, help=files_help)
    # seed option
    seed_help = 'Seed the wiki is drawn from (default: 0).'
    command.add_argument('--seed', type=_seed, default=0, help=seed_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    summary = 'Count the system calls of the Rust side against their record.'
    command = commands.add_parser(_SYSCALLS, help=summary, description=summary)
    # write flag
    write_help = f'Record the counts in {syscalls.PATH.name} instead.'
    command.add_argument('--write', action='store_true', help=write_help)
    # work folder option
    work_help = 'Folder the harness makes one new folder in.'
    command.add_argument('--work', type=pathlib.Path, required=True, help=work_help)
    # parse arguments
    options = parser.parse_args(argv)
    logging.basicConfig(level=logging.INFO, format='%(message)s')
    # NOTE: an uncaught exception exits 1, the code that says a result is not
    #   the expected one, so an error of the harness itself is caught here
    try:
        return _run(parser, options)
    except Exception:
        traceback.print_exc()
        return 2


# ------ helper functions


def _instant(value: str) -> str:
    """Return ``value``, a ``--now`` argument, if it is an instant the engines take.

    An engine refuses any other value on every command, so both sides of
    such a run would fail alike without running a wiki command; an empty
    one leaves the clock unfixed. Surrounding whitespace, which an engine
    strips, is refused too: the result file records the instant as given.

    Raises:
        argparse.ArgumentTypeError: If ``value`` is not an RFC 3339
            date-time in the form ``WIKI_FREEZE_TIME`` takes, or names no
            instant in the allowed UTC years.

    """
    first, last = _YEARS
    message = (
        f'The instant must be an RFC 3339 date-time in the UTC years {first}'
        f' to {last}, like {_NOW}, got {value!r}.'
    )
    # NOTE: fromisoformat reads more forms than this one, and which ones turns
    #   on the Python version: the pattern fixes the form, and fromisoformat
    #   only checks the calendar date
    if _INSTANT.fullmatch(value) is None:
        raise argparse.ArgumentTypeError(message)
    try:
        instant = dt.datetime.fromisoformat(value).astimezone(dt.UTC)
    except (ValueError, OverflowError):
        raise argparse.ArgumentTypeError(message) from None
    if not (first <= instant.year <= last):
        raise argparse.ArgumentTypeError(message)
    return value


def _seed(value: str) -> int:
    """Return ``value``, a ``--seed`` argument, as a seed.

    Raises:
        argparse.ArgumentTypeError: If ``value`` is not a whole number
            from zero up.

    """
    if not (value.isascii() and value.isdigit()):
        raise argparse.ArgumentTypeError(
            f'A seed must be a whole number from zero up, got {value!r}.'
        )
    return int(value)


def _run(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Run the parsed command and return the exit code."""
    if options.command == 'oracle':
        return _oracle(parser, options)
    if options.command == _SUITE:
        return _suite(parser, options)
    if options.command == _REPLAY:
        return _replay(parser, options)
    if options.command == _ARGV:
        return _argv(parser, options)
    if options.command == _FIXTURES:
        return _fixtures(parser, options)
    if options.command == _PERTURB:
        return _perturb(parser, options)
    if options.command == _INTERPRETERS:
        return _interpreters(parser, options)
    if options.command == _MERGES:
        return _merges(parser, options)
    if options.command == _GATE:
        return _gate(parser, options)
    if options.command == _DAILY:
        return _daily(parser, options)
    if options.command == _FORMATMAP:
        return _formatmap(parser)
    if options.command == _NARRATION:
        return _narration(parser)
    if options.command == _TABLES:
        return _tables(parser, options)
    if options.command == _PROBE:
        return _probe(parser, options)
    if options.command == _CONTAINER:
        return _container(parser, options)
    if options.command == _CONTRACTS:
        return _contracts(parser, options)
    if options.command == _MDFORMAT:
        return _mdformat(parser, options)
    if options.command == _SCALE:
        return _scale(parser, options)
    if options.command == _SYSCALLS:
        return _syscalls(parser, options)
    # read the registry
    try:
        entries = registry.load()
    except ValueError as e:
        parser.error(f'{e}')
    # read the sides and the corpora
    try:
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
        corpora = config.load_corpora(options.corpora)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the corpora to run on
    labels = options.corpus or list(corpora)
    unknown = [label for label in labels if label not in corpora]
    if unknown:
        parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
    if not labels:
        parser.error(f'{options.corpora} declares no corpus.')
    # resolve the sides to run: two whole sides, or v1 and a second engine
    engine = None
    if options.command == 'matrix':
        engine = options.engine
        pair = [options.a, options.b]
        if (engine is not None) and (any(pair) or options.registered):
            parser.error(
                '--engine names v1 and a second engine, in place of --a, --b and'
                ' --registered.'
            )
        if (engine is None) and (None in pair):
            parser.error('matrix takes --a and --b, or --engine in their place.')
        if engine == suite.REFERENCE:
            parser.error(f'--engine names {engine!r}, the side v1 runs as.')
        if (engine is None) and (options.a == options.b):
            parser.error(f'--a and --b both name {options.a!r}.')
        if options.doctored and (engine is None):
            parser.error(
                '--doctored runs the doctored checks of v1, which --engine names.',
            )
        if options.doctored and (options.stage or options.keep):
            parser.error(
                '--doctored runs on the whole matrix and leaves no tree, which'
                ' --stage and --keep change.'
            )
        names = pair if engine is None else [suite.REFERENCE, engine]
    else:
        names = [options.side]
    try:
        chosen = _sides(names, declared, path=options.sides)
        commands = _ported(engine)
    except ValueError as e:
        parser.error(f'{e}')
    # v1 with a second engine runs under two hash seeds, for the clean check
    base = chosen[0]
    if engine is not None:
        chosen = [*selfcheck._seeded(base), chosen[-1]]
    # refuse every corpus the harness cannot snapshot before the first one runs
    try:
        for label in labels:
            runner.validate(corpora[label], work=options.work / label)
    except ValueError as e:
        parser.error(f'{e}')
    # probe every side before anything is snapshotted
    try:
        header = _header(chosen, now=options.now)
    except ValueError as e:
        parser.error(f'{e}')
    header['registry'] = {id: entry.status for id, entry in entries.items()}
    # run each corpus and write its result file
    options.out.mkdir(parents=True, exist_ok=True)
    failed = False
    # list the entries that are not ready for a release
    if options.command == 'registry':
        waits = registry.unready(entries)
        for line in waits:
            print(f'registry: {line}')
        failed = options.release and bool(waits)
    faulted = False
    for label in labels:
        corpus = corpora[label]
        work = options.work / label
        if options.command == 'matrix':
            sides = chosen
            again = None
            if engine is not None:
                one, again, second = chosen
                sides = [one, second, replay.threaded(second)]
            document, passed, sound = _matrix(
                corpus=corpus,
                sides=sides,
                work=work,
                options=options,
                commands=commands,
                again=again,
                base=base,
            )
            faulted = faulted or not sound
        else:
            document, passed = _selfcheck(corpus, base, work=work, options=options)
        document = {**header, **document}
        text = json.dumps(document, indent=2)
        (options.out / f'{label}.json').write_text(text + '\n', encoding='utf-8')
        failed = failed or not passed
    if faulted:
        return 2
    if failed:
        return 1
    return 0


def _oracle(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Build the oracle, or check its file, and return the exit code."""
    named = oracle.load()
    if options.action == 'check':
        verdicts = oracle.check(named, skip=options.skip)
        for verdict in verdicts:
            result = 'passed' if verdict.passed else 'FAILED'
            print(f'{verdict.name}: {result}: {verdict.detail}')
        if all(verdict.passed for verdict in verdicts):
            return 0
        return 1
    unknown = [name for name in options.side or () if name not in named.builds]
    if unknown:
        parser.error(f'{named.path.name} names no side {unknown!r}.')
    try:
        oracle.ensure(named, names=options.side)
    except ValueError as e:
        parser.error(f'{e}')
    return 0


def _suite(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Run the CLI suite and return the exit code."""
    # read the ported commands, the registry, the routing table and the sides
    try:
        commands = ported.load()
        entries = registry.load()
        routes = routing.load(entries=entries, crates=ported.members())
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        if not commands:
            parser.error(
                f'{ported.PATH.name} lists no command, so no call would reach'
                f' {options.engine!r}.'
            )
        names.append(options.engine)
    try:
        chosen = _sides(names, declared, path=options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse the work folder and probe every side before a test runs. pytest
    # runs in the oracle checkout, so it is handed the folder's full path
    work = options.work.resolve() / _SUITE
    try:
        suite.validate(work)
        header = _header(chosen, now=_NOW)
    except ValueError as e:
        parser.error(f'{e}')
    # the tests bring their own clock, and the terminal table reads none
    del header['now']
    reference, *engines = chosen
    work.mkdir(parents=True)
    dispatcher = dispatch.build(
        work / 'bin',
        reference=reference,
        engine=engines[0] if engines else None,
        commands=commands,
    )
    explained = {
        test: route.cite for test, route in routes.items() if route.cite in entries
    }
    result = suite.run(
        suite.source(oracle.load()),
        dispatcher,
        work=work / 'tests',
        only=options.test or (),
        jobs=options.jobs,
        explained=explained,
    )
    # write the result file and pytest's output before the terminal table
    # runs, so an error of the table leaves the tests' result behind
    document = {**header, 'ported': list(dispatcher.commands), **result.report}
    options.out.mkdir(parents=True, exist_ok=True)
    path = options.out / f'{_SUITE}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    _save({'pytest.txt': result.log}, options.out / _SUITE)
    table = terminal.run(reference, dispatcher, work=work / 'terminal')
    # add the table to the result file, and write the streams that differ
    document['terminal'] = {
        'cases': table.report,
        'differences': [dataclasses.asdict(item) for item in table.differences],
    }
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    _save(table.streams, options.out / _SUITE)
    # print how much ran on each side, then what is not the expected result
    counts = result.report['counts']
    outcomes = ', '.join(
        f'{count} {outcome}' for outcome, count in counts['outcomes'].items()
    )
    left = len(result.report['deselected'])
    print(f'{_SUITE}: {counts["tests"]} tests: {outcomes}; {left} left out')
    for name, count in {**counts['sides'], **counts['commands']}.items():
        print(f'{_SUITE}: {name}: {count["calls"]} calls of {count["tests"]} tests')
    print(f'{_SUITE}: {counts["uncalled"]} tests called no side')
    for test, cite in result.report['excused'].items():
        print(f'  excused: {test}: {cite}')
    for finding in result.findings:
        print(f'  {finding.kind}: {finding.subject}')
    count = len(table.differences)
    s = 's' if count != 1 else ''
    print(f'{terminal.STAGE}: {count} difference{s}')
    for difference in table.differences:
        line = _line(difference)
        print(f'  {line}')
    if result.findings or table.differences:
        return 1
    shutil.rmtree(work)
    return 0


def _replay(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Record the calls of v1's tests, replay them, and return the exit code."""
    # read the registry, the routing table, the kind list, the ported commands
    # and the sides
    try:
        entries = registry.load()
        routes = routing.load(entries=entries, crates=ported.members())
        listed = kinds.load()
        commands = ported.load()
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        if not commands:
            parser.error(
                f'{ported.PATH.name} lists no command, so no call would reach'
                f' {options.engine!r}.'
            )
        names.append(options.engine)
    try:
        chosen = _sides(names, declared, path=options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse the work folder and probe every side before a test runs
    work = options.work.resolve() / _REPLAY
    try:
        suite.validate(work)
        header = _header(chosen, now=_NOW)
    except ValueError as e:
        parser.error(f'{e}')
    # each call brings its own clock
    del header['now']
    reference, *engines = chosen
    work.mkdir(parents=True)
    # record the calls with v1 alone: a record is what v1 did in the test
    named = suite.source(oracle.load())
    dispatcher = dispatch.build(work / 'bin', reference=reference)
    recording = record.run(
        named,
        dispatcher,
        work=work / 'record',
        only=options.test or (),
        jobs=options.jobs,
    )
    options.out.mkdir(parents=True, exist_ok=True)
    _save({'pytest.txt': recording.tests.log}, options.out / _REPLAY)
    # replay every call on v1 under two hash seeds, or the calls of the ported
    # commands on v1 and on the engine, which also runs each on one thread
    explained = {
        test: route.cite for test, route in routes.items() if route.cite in entries
    }
    if engines:
        sides = [reference, engines[0], replay.threaded(engines[0])]
        result = replay.run(
            recording,
            sides,
            commands=commands,
            routed=routes,
            explained=explained,
            second=True,
            modes=options.every_mode,
            jobs=options.jobs,
            versions=_versions(header, sides),
        )
    else:
        sides = selfcheck._seeded(reference)
        result = replay.run(
            recording,
            sides,
            routed=routes,
            explained=explained,
            modes=options.every_mode,
            jobs=options.jobs,
        )
    findings = list(result.findings)
    document = {
        **header,
        'runs': [item.name for item in sides],
        **result.report,
        'tests': recording.tests.report['tests'],
        'deselected': recording.tests.report['deselected'],
    }
    # make the format calls again, and run the controls on a whole recording
    if not engines:
        found, document['formats'] = replay.formats(
            recording,
            named,
            reference,
            work=work / 'formats',
            routed=routes,
        )
        findings.extend(found)
        lines = [json.dumps(entry) + '\n' for entry in recording.formats]
        _save({'formats.jsonl': ''.join(lines).encode('utf-8')}, options.out / _REPLAY)
        differing = document['formats']['differing']
        formatted = [test for entry in recording.formats for test in entry['tests']]
        findings.extend(replay.unneeded(routes, result.report, differing, formatted))
        document['controls'] = {}
        for name in replay.CONTROLS if not options.test else ():
            found, document['controls'][name] = replay.control(
                recording,
                reference,
                name,
                jobs=options.jobs,
            )
            findings.extend(found)
    # a whole recording holds the commands of the CLI tests' helper
    if not options.test:
        findings.extend(replay.unrecorded(recording))
    # a whole replay of v1 alone accounts for every test and every kind of v1
    if not (engines or options.test):
        collected = homes.collect(named, dispatcher, work=work / 'collect')
        found, document['homes'] = homes.check(
            collected=collected,
            recording=recording,
            report=result.report,
            formats=document['formats'],
            routes=routes,
            folder=named.folder,
            ported=[ported.command(entry) for entry in commands],
        )
        findings.extend(found)
        found, document['kind_list'] = kinds.check(
            listed,
            recording,
            result.report,
            routes,
        )
        findings.extend(found)
    document['findings'] = [dataclasses.asdict(finding) for finding in findings]
    path = options.out / f'{_REPLAY}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    _save(result.streams, options.out / _REPLAY)
    # print how much was replayed, then what is not the expected result
    counts = result.report['counts']
    print(
        f'{_REPLAY}: {counts["calls"]} calls of {counts["tests"]} tests:'
        f' {counts["replayed"]} replayed, {counts["unformed"]} with no command'
        f' line, {counts["unfaithful"]} unfaithful; {counts["tests_routed"]}'
        f' tests routed'
    )
    for name, count in counts['commands'].items():
        print(f'{_REPLAY}: {name}: {count["replayed"]} of {count["calls"]} calls')
    if options.every_mode:
        moded = collections.Counter(row['mode'] for row in result.report['modes'])
        for mode, count in sorted(moded.items()):
            print(f'{_REPLAY}: mode {mode}: {count} calls')
    left = result.report['unrecorded']
    if left:
        total = sum(left.values())
        print(f'{_REPLAY}: {total} commands of {len(left)} tests left no record')
    if 'formats' in document:
        made = document['formats']
        print(f'{_REPLAY}: {made["calls"]} format calls, {made["distinct"]} distinct')
    for name, count in document.get('controls', {}).items():
        print(
            f'{_REPLAY}: control {name}: {count["reported"]} of'
            f' {count["doctored"]} doctored calls reported'
        )
    count = len(result.report['outside'])
    print(f'{_REPLAY}: {count} calls ran on input outside the supported set')
    if 'homes' in document:
        held = document['homes']
        places = ', '.join(f'{count} {home}' for home, count in held['homes'].items())
        print(
            f'{_REPLAY}: {held["tests"]} tests of v1: {places};'
            f' {len(held["skipped"])} skipped here'
        )
        places = ', '.join(
            f'{count} to {place}' for place, count in held['routed'].items()
        )
        print(f'{_REPLAY}: routed: {places}')
        for family, homed in document['kind_list'].items():
            places = ', '.join(f'{count} {home}' for home, count in homed.items())
            label = family.removesuffix('s')
            print(f'{_REPLAY}: {sum(homed.values())} {label} kinds: {places}')
    for finding in findings:
        line = _line(finding)
        print(f'  {line}')
    count = len(result.differences)
    s = 's' if count != 1 else ''
    print(f'{_REPLAY}: {count} difference{s}')
    for difference in result.differences:
        line = _line(difference)
        print(f'  {line}')
    for entry in result.excused:
        line = _line(entry)
        print(f'  registered: {line}')
    if findings or result.differences:
        return 1
    shutil.rmtree(work)
    return 0


def _argv(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Run the argv table and return the exit code."""
    # read the registry, the table and the sides
    try:
        entries = registry.load()
        cases = argv.load(entries=entries)
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        names.append(options.engine)
    try:
        chosen = _sides(names, declared, path=options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse the work folder and probe every side before a case runs
    work = options.work.resolve() / _ARGV
    try:
        suite.validate(work)
        header = _header(chosen, now=argv.NOW)
    except ValueError as e:
        parser.error(f'{e}')
    reference, *engines = chosen
    # compare v1 with itself under two hash seeds, or v1 with the engine, which
    # also runs every case on one thread
    if engines:
        sides = [reference, engines[0], replay.threaded(engines[0])]
    else:
        sides = selfcheck._seeded(reference)
    versions = _versions(header, sides)
    work.mkdir(parents=True)
    result = argv.run(
        sides=sides,
        cases=cases,
        work=work / 'runs',
        versions=versions,
        second=bool(engines),
        refuses=bool(engines) and (options.engine not in oracle.load().builds),
    )
    document = {
        **header,
        'runs': [item.name for item in sides],
        'cases': result.report,
        'differences': [dataclasses.asdict(item) for item in result.differences],
        'excused': [dataclasses.asdict(item) for item in result.excused],
    }
    # run the control on v1 alone: a command line run as another is reported
    failure = None
    if not engines:
        failure, document['control'] = argv.control(
            reference=reference,
            cases=cases,
            work=work / 'control',
            version=_versions(header, [reference])[reference.name],
        )
    options.out.mkdir(parents=True, exist_ok=True)
    path = options.out / f'{_ARGV}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    _save(result.streams, options.out / _ARGV)
    # print the differences, the excused commands and the control
    count = len(result.differences)
    s = 's' if count != 1 else ''
    print(f'{_ARGV}: {len(cases)} command lines: {count} difference{s}')
    for difference in result.differences:
        line = _line(difference)
        print(f'  {line}')
    for excused in result.excused:
        line = _line(excused)
        print(f'  registered: {line}')
    if not engines:
        verdict = 'reported' if failure is None else f'FAILED: {failure}'
        print(f'{_ARGV}: control: {verdict}')
    passed = not (result.differences or (failure is not None))
    if not passed:
        return 1
    shutil.rmtree(work)
    return 0


def _fixtures(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Write the fixture families, run each, and return the exit code."""
    # read the registry and the sides
    try:
        entries = registry.load()
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        names.append(options.engine)
    elif options.doctored:
        parser.error('--doctored runs the doctored checks of v1, which --engine names.')
    try:
        chosen = _sides(names, declared, path=options.sides)
        commands = _ported(options.engine)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse the work folder and the families, and probe every side, before
    # a family is written
    work = options.work.resolve() / _FIXTURES
    known = {family.name: family for family in fixtures.families()}
    named = options.family
    if options.every:
        if named is not None:
            parser.error('--every runs every family, and --family names some.')
        named = [name for name, family in known.items() if not family.entry]
    unknown = [name for name in named or () if name not in known]
    if unknown:
        parser.error(f'No fixture family is named {unknown!r}; they are {[*known]!r}.')
    # a tree a second engine refuses is no corpus: v1's own commands fail on
    # some, and the matrix holds a failure against the side
    refused = {name: known[name].entry for name in named or () if known[name].entry}
    if refused:
        parser.error(
            f'No run compares on a tree a second engine refuses, by registry'
            f' entry: {refused!r}.'
        )
    # write the families: v1 against itself under two hash seeds, and the
    # engine against the first of them, which also runs on one thread
    reference, *engines = chosen
    sides = selfcheck._seeded(reference)
    again = None
    recorded = chosen
    if engines:
        one, again = sides
        sides = [one, engines[0], replay.threaded(engines[0])]
        recorded = [one, again, engines[0]]
    try:
        fixtures.validate(work)
        header = _header(recorded, now=options.now)
    except ValueError as e:
        parser.error(f'{e}')
    header['registry'] = {id: entry.status for id, entry in entries.items()}
    try:
        corpora = fixtures.generate(work / _TREES, names=named)
    except ValueError as e:
        parser.error(f'{e}')
    written = [corpus.label for corpus in corpora]
    left = [
        family.name
        for family in fixtures.families()
        if (not family.entry) and (family.name not in written)
    ]
    if named is None:
        for name in left:
            print(f'{_FIXTURES}: left out, the file system cannot hold it: {name}')
        header['left_out'] = left
    # run each family and write its result file
    options.out.mkdir(parents=True, exist_ok=True)
    failed = False
    faulted = False
    for corpus in corpora:
        folder = work / _RUNS / corpus.label
        plan = runner.prepare(corpus, work=folder, seed=options.seed)
        # a family that runs the matrix takes the doctored checks too
        records: dict[str, compare.Run] = {}
        doctored = options.doctored and not corpus.alone
        each = selfcheck._recorder(records) if doctored else None
        result = runner.run(
            plan=plan,
            sides=sides,
            now=options.now,
            commands=commands,
            each=each,
            again=again,
        )
        checks = []
        if doctored:
            checks = selfcheck.checks(plan, reference, records, now=options.now)
        sound = not (result.clean or result.clean_excused)
        sound = sound and all(check.passed for check in checks)
        if sound:
            runner.discard(plan)
        document = {**header, **result.report}
        _save(result.streams, options.out / corpus.label)
        # print and record the clean check and the doctored checks, which say
        # whether the family's other results count
        if again is not None:
            document['clean'] = _clean(corpus.label, result)
        if options.doctored:
            if corpus.alone:
                print(f'{corpus.label}: doctored: none, the family runs no matrix')
            document['checks'] = _checked(corpus, checks, out=options.out)
        # print the differences and the searches that found nothing
        count = len(result.differences)
        s = 's' if count != 1 else ''
        print(f'{corpus.label}: {count} difference{s}')
        for difference in result.differences:
            line = _line(difference)
            print(f'  {line}')
        for excused in result.excused:
            line = _line(excused)
            print(f'  registered: {line}')
        for name in _no_hits(result.report):
            print(f'  found nothing: {name}')
        # two builds of v1 have nothing registered between them
        if result.differences or (result.excused and not engines):
            failed = True
        # print how much of each stage the engine took
        if commands is not None:
            lines, took = _taken(result.report, engines[0].name)
            for line in lines:
                print(f'  {line}')
            failed = failed or not took
        faulted = faulted or not sound
        text = json.dumps(document, indent=2)
        (options.out / f'{corpus.label}.json').write_text(text + '\n', encoding='utf-8')
    if faulted:
        return 2
    if failed:
        return 1
    shutil.rmtree(work)
    return 0


def _perturb(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Perturb trees by a seed, run each, and return the exit code."""
    loop = options.mode == _LOOP
    # read the registry, the kind list, the seeds, the sides and the corpora
    try:
        entries = registry.load()
        listed = kinds.load()
        perturb.validate(listed)
        seeds = _perturb_seeds(options)
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
        corpora = {}
        if options.corpora is not None:
            corpora = config.load_corpora(options.corpora)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the corpora to run on
    labels = options.corpus or list(corpora)
    if options.corpora is None:
        if options.corpus:
            parser.error('--corpus names a corpus, and no --corpora file declares one.')
    else:
        if loop and (options.family or options.every):
            parser.error('--corpora names the trees of the loop, and so does --family.')
        unknown = [label for label in labels if label not in corpora]
        if unknown:
            parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
        twice = sorted({label for label in labels if labels.count(label) > 1})
        if twice:
            parser.error(f'--corpus names a corpus twice: {twice!r}.')
        if not labels:
            parser.error(f'{options.corpora} declares no corpus.')
    if loop and options.every and (options.family is not None):
        parser.error('--every runs every tree, and --family names some.')
    if loop and (options.jobs is not None) and (options.jobs < 1):
        parser.error(f'--jobs must be at least 1, got {options.jobs}.')
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        names.append(options.engine)
    try:
        chosen = _sides(names, declared, path=options.sides)
        commands = _ported(options.engine)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse the work folder and the corpora, and probe every side, before a
    # tree is written
    work = options.work.resolve() / _PERTURB
    # v1 against itself under two hash seeds, and the engine against the
    # first of them, which also runs on one thread
    reference, *engines = chosen
    sides = selfcheck._seeded(reference)
    again = None
    recorded = chosen
    if engines:
        one, again = sides
        sides = [one, engines[0], replay.threaded(engines[0])]
        recorded = [one, again, engines[0]]
    try:
        fixtures.validate(work)
        for label in labels:
            if loop:
                perturb.carvable(corpora[label])
            else:
                runner.validate(corpora[label], work=work / _RUNS / label)
        header = _header(recorded, now=options.now)
    except ValueError as e:
        parser.error(f'{e}')
    header['registry'] = {id: entry.status for id, entry in entries.items()}
    # write the trees of a loop: the small ones of the harness, or the wiki of
    # each corpus in a repository of its own
    trees = [corpora[label] for label in labels]
    if loop and (options.corpora is not None):
        trees = [perturb.carve(tree, work / _TREES) for tree in trees]
    elif loop:
        try:
            trees, left = perturb.trees(
                work / _TREES,
                names=options.family,
                every=options.every,
            )
        except ValueError as e:
            parser.error(f'{e}')
        for name in left:
            print(f'{_PERTURB}: left out, the file system cannot hold it: {name}')
        header['left_out'] = left
    # a fresh seed is known nowhere else until its tree has run
    fresh = options.seed is None
    if loop:
        fresh = options.fresh is not None
    if fresh:
        drawn = ' '.join(f'{seed}' for seed in seeds)
        print(f'{_PERTURB}: fresh seeds: {drawn}', flush=True)
    # a loop prints one line for each tree and seed, and none for each stage
    if loop:
        logging.getLogger('parity').setLevel(logging.WARNING)
    # run each tree under each seed: a corpus alone, the trees of a loop
    # several at once
    pairs = [(tree, seed) for tree in trees for seed in seeds]
    jobs = 1
    shared: contextlib.AbstractContextManager[None] = contextlib.nullcontext()
    if loop:
        jobs = options.jobs or os.cpu_count() or 1
        shared = manifest.share(jobs)
    trial = functools.partial(
        perturb.run,
        sides=sides,
        work=work / _RUNS,
        now=options.now,
        loop=loop,
        second=bool(engines),
        commands=commands,
        again=again,
    )

    def attempt(tree: Corpus, seed: int) -> Union[perturb.Trial, Exception]:
        """Run one tree under one seed, and return the trial or the error that ended it."""
        # NOTE: an error must not take the results of the other trials with
        #   it: a loop runs for hours, and one copy that fails would end it
        try:
            return trial(tree, seed)
        except Exception as e:
            traceback.print_exc()
            return e

    options.out.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    rows: dict[str, list[dict[str, Any]]] = {tree.label: [] for tree in trees}
    shown = []
    named: dict[str, set[str]] = {family: set() for family in kinds.FAMILIES}
    met: dict[str, set[str]] = {family: set() for family in kinds.FAMILIES}
    taken: dict[str, list[int]] = {}
    failed = 0
    faulted = 0
    errors = 0
    with shared, concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
        tried = pool.map(attempt, *zip(*pairs))
        for (tree, seed), done in zip(pairs, tried):
            label = tree.label
            if isinstance(done, Exception):
                error = f'{type(done).__name__}: {done}'
                print(f'{label} seed {seed}: error: {error}')
                rows[label].append({'seed': seed, 'error': error})
                errors += 1
            else:
                row = _tried(
                    done,
                    header=header,
                    out=options.out,
                    loop=loop,
                    again=again is not None,
                )
                rows[label].append(row)
                shown.extend(done.shown.values())
                failed += done.failed
                faulted += not done.sound
                # add up the kinds the operators named and the cases showed
                for family, found in done.compared.items():
                    met[family].update(found)
                    for given in done.perturbation.expected.values():
                        named[family].update(given[family])
                # add up how much of each stage the engine took
                stages = done.result.report['stages'] if commands is not None else ()
                for stage in stages:
                    held = stage['engine']
                    count = taken.setdefault(stage['name'], [0, 0])
                    count[0] += held['took']
                    count[1] += held['took'] + len(held['left'])
            # a tree of a loop has one result file, with a row for each seed
            # that has ended
            if loop:
                document = {**header, 'corpus': label, 'seeds': rows[label]}
                text = json.dumps(document, indent=2)
                path = options.out / f'{label}.json'
                path.write_text(text + '\n', encoding='utf-8')
    # a run of every tree holds the kind list to the kinds the trees show
    findings = []
    if not (options.corpus or (loop and options.family) or errors):
        findings = perturb.unshown(listed, shown)
    # a run with an engine holds the engine to every kind its trees were given
    if engines and not errors:
        findings.extend(perturb.uncompared(named, met))
    for finding in findings:
        line = _line(finding)
        print(f'  {line}')
    # write the result file of the run, and print how much ran
    seconds = round(time.monotonic() - started, 1)
    document = {
        **header,
        'mode': options.mode,
        'seeds': seeds,
        'trees': [tree.label for tree in trees],
        'failed': failed,
        'faulted': faulted,
        'errors': errors,
        'findings': [dataclasses.asdict(finding) for finding in findings],
        'seconds': seconds,
    }
    if engines:
        document['compared'] = {family: sorted(met[family]) for family in met}
    if commands is not None:
        document['ported'] = list(commands)
        document['engine'] = {
            name: {'took': took, 'cases': cases}
            for name, (took, cases) in taken.items()
        }
    path = options.out / f'{_PERTURB}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    s = 's' if len(seeds) != 1 else ''
    on = 'trees' if len(trees) != 1 else 'tree'
    ended = f', {errors} ended in an error' if errors else ''
    ended += f', {faulted} failed the clean check' if faulted else ''
    # a stage in which the engine took no case compared v1 with itself
    for name, (took, cases) in taken.items():
        line = f'{name}: {engines[0].name} took {took} of {cases} cases'
        if not took:
            line = f'{name}: not compared: {engines[0].name} took none of {cases} cases'
        print(f'{_PERTURB}: {line}')
    print(
        f'{_PERTURB}: {len(seeds)} seed{s} on {len(trees)} {on}: {failed} of'
        f' {len(pairs)} failed{ended}, {seconds:.0f} s'
    )
    if errors or faulted:
        return 2
    if failed or findings:
        return 1
    shutil.rmtree(work)
    return 0


def _tried(
    done: perturb.Trial,
    header: Mapping[str, Any],
    *,
    out: pathlib.Path,
    loop: bool,
    again: bool,
) -> dict[str, Any]:
    """Print what one tree showed under one seed, and write its result file.

    A corpus has one result file, ``<out>/<label>.json``. In a loop only a
    tree that failed under a seed gets one, ``<out>/<label>/<seed>.json``,
    and every other is the row this returns. The streams of a case that
    differs are saved beside the result file. A search by the
    perturbation's tag that found nothing is a finding; any other search
    that found nothing is printed and fails nothing.
    """
    result = done.result
    row = {
        'seed': done.seed,
        'differences': len(result.differences),
        'findings': len(done.findings),
        'excused': len(result.excused),
        'clean': done.sound,
        'seconds': done.seconds,
    }
    target = out / f'{done.label}.json'
    streams = out / done.label
    if loop:
        target = out / done.label / f'{done.seed}.json'
        streams = out / done.label / f'{done.seed}'
    # a trial with a second engine holds v1 against itself too; a loop
    # prints the clean check of a tree that failed it alone
    clean = None
    if again and ((not loop) or (not done.sound)):
        clean = _clean(f'{done.label} seed {done.seed}', result)
    if done.failed or (not done.sound) or (not loop):
        document = {
            **header,
            **result.report,
            'perturbation': dataclasses.asdict(done.perturbation),
            'kinds': done.shown,
            'compared': {
                family: list(found) for family, found in done.compared.items()
            },
            'findings': [dataclasses.asdict(finding) for finding in done.findings],
            'seconds': done.seconds,
        }
        if clean is not None:
            document['clean'] = clean
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
        _save(result.streams, streams)
    # print the differences, the findings and the searches that found nothing
    count = len(result.differences)
    s = 's' if count != 1 else ''
    print(f'{done.label} seed {done.seed}: {count} difference{s}')
    for difference in result.differences:
        line = _line(difference)
        print(f'  {line}')
    for excused in result.excused:
        line = _line(excused)
        print(f'  registered: {line}')
    for finding in done.findings:
        line = _line(finding)
        print(f'  {line}')
    for name in _no_hits(result.report):
        print(f'  found nothing: {name}')
    return row


def _perturb_seeds(options: argparse.Namespace) -> list[int]:
    """Return the seeds of a perturbation run.

    A corpus takes the seed the run names, or a fresh one. A loop takes the
    seeds the run names, as many fresh ones as it asks for, or the committed
    list.

    Raises:
        ValueError: If a loop names seeds and asks for fresh ones, if it
            asks for fewer than one, or if the committed list breaks a
            rule of :func:`parity.perturb.load_seeds`.

    """
    fresh = random.SystemRandom()
    if options.mode == _CORPUS:
        if options.seed is not None:
            return [options.seed]
        return [fresh.randrange(_SEEDS)]
    if options.fresh is not None:
        if options.seed:
            raise ValueError('--fresh draws the seeds, and --seed names some.')
        if options.fresh < 1:
            raise ValueError(f'--fresh must be at least 1, got {options.fresh}.')
        return [fresh.randrange(_SEEDS) for _ in range(options.fresh)]
    if options.seed:
        return list(dict.fromkeys(options.seed))
    return list(perturb.load_seeds())


def _interpreters(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Compare the alt side with the oracle on each corpus, and return the exit code."""
    # read the registry, the oracle file and the corpora
    try:
        entries = registry.load()
        interpreters.validate(oracle.load())
        corpora = config.load_corpora(options.corpora)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the corpora to run on
    labels = options.corpus or list(corpora)
    unknown = [label for label in labels if label not in corpora]
    if unknown:
        parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
    twice = sorted({label for label in labels if labels.count(label) > 1})
    if twice:
        parser.error(f'--corpus names a corpus twice: {twice!r}.')
    if not labels:
        parser.error(f'{options.corpora} declares no corpus.')
    # resolve the three v1 sides
    names = [interpreters.REFERENCE, interpreters.COMPARED, interpreters.CROSSED]
    try:
        chosen = _sides(names, {}, path=None)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse every corpus the harness cannot snapshot, and probe every side,
    # before the first one runs
    try:
        for label in labels:
            runner.validate(corpora[label], work=options.work / label)
        header = _header(chosen, now=options.now)
    except ValueError as e:
        parser.error(f'{e}')
    header['registry'] = {id: entry.status for id, entry in entries.items()}
    # ask the two interpreters what they make of every code point
    reference, compared, _ = chosen
    changed = interpreters.changed(reference, compared)
    properties = collections.Counter(
        name for differing in changed.values() for name in differing
    )
    header['points'] = {'changed': len(changed), 'properties': dict(properties)}
    count = len(changed)
    s = 's' if count != 1 else ''
    print(f'{_INTERPRETERS}: the sides differ on {count} code point{s}', flush=True)
    # run each corpus and write its result file
    options.out.mkdir(parents=True, exist_ok=True)
    failed = False
    for label in labels:
        trial = interpreters.run(
            corpora[label],
            sides=chosen,
            changed=changed,
            work=options.work / label,
            now=options.now,
            seed=options.seed,
        )
        document = {**header, **interpreters.report(trial, changed)}
        text = json.dumps(document, indent=2)
        (options.out / f'{label}.json').write_text(text + '\n', encoding='utf-8')
        _save(trial.result.streams, options.out / label)
        if trial.again is not None:
            _save(trial.again.streams, options.out / label / interpreters.CROSSED)
        # print the differences with their causes, and the searches that
        # found nothing
        causes = {cause.item: cause.cause for cause in trial.causes}
        count = len(trial.result.differences)
        s = 's' if count != 1 else ''
        print(f'{label}: {count} difference{s}')
        for difference in trial.result.differences:
            line = _line(difference)
            if difference in causes:
                line = f'{line} ({causes[difference]})'
            print(f'  {line}')
        for excused in trial.result.excused:
            line = _line(excused)
            print(f'  registered: {line} ({causes[excused]})')
        for name in _no_hits(trial.result.report):
            print(f'  found nothing: {name}')
        # print what the second run shows of the crossed side alone
        if trial.again is not None:
            found = [item for item in trial.alone if isinstance(item, Difference)]
            count = len(found)
            s = 's' if count != 1 else ''
            print(f'{label}: {count} difference{s} of the crossed side alone')
            for item in trial.alone:
                line = _line(item)
                if isinstance(item, Excused):
                    line = f'registered: {line}'
                print(f'  {line}')
        # print the names that hold a changed code point
        count = len(trial.hits)
        s = 's' if count != 1 else ''
        print(f'{label}: {count} name{s} of {trial.names} with a changed code point')
        for hit in trial.hits:
            path = hit.path.encode('utf-8', 'backslashreplace').decode('utf-8')
            spelled = ' '.join(interpreters.spell(point) for point in hit.points)
            print(f'  {path}: {spelled}')
        failed = failed or trial.failed
    if failed:
        return 1
    return 0


def _merges(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Replay the merges of each history, compare the sides, and return the exit code."""
    # read the registry, the sides and the corpora
    try:
        entries = registry.load()
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
        corpora = config.load_corpora(options.corpora)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the corpora whose histories are replayed
    labels = options.corpus or list(corpora)
    unknown = [label for label in labels if label not in corpora]
    if unknown:
        parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
    twice = sorted({label for label in labels if labels.count(label) > 1})
    if twice:
        parser.error(f'--corpus names a corpus twice: {twice!r}.')
    if not labels:
        parser.error(f'{options.corpora} declares no corpus.')
    if (options.sample is not None) and (options.sample < 1):
        parser.error(f'--sample must be at least 1, got {options.sample}.')
    if (options.whole_sample is not None) and (options.whole_sample < 1):
        parser.error(f'--whole-sample must be at least 1, got {options.whole_sample}.')
    if (options.one_thread is not None) and (options.one_thread < 1):
        parser.error(f'--one-thread must be at least 1, got {options.one_thread}.')
    if (options.one_thread is not None) and (options.engine is None):
        parser.error('--one-thread names the merges an engine runs on one thread.')
    if (options.jobs is not None) and (options.jobs < 1):
        parser.error(f'--jobs must be at least 1, got {options.jobs}.')
    if options.new and (options.cache is None):
        parser.error(
            '--new names the merges a cache does not hold, and no --cache is given.'
        )
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        names.append(options.engine)
    try:
        chosen = _sides(names, declared, path=options.sides)
        commands = _ported(options.engine, merges.COMMANDS)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse the work folder and the histories, and probe every side, before
    # a repository is snapshotted
    work = options.work.resolve() / _MERGES
    at = work / _AT
    if options.at is not None:
        at = options.at.resolve()
    try:
        fixtures.validate(work)
        fixtures.validate(at)
        told = merges.histories([corpora[label] for label in labels])
        for history in told:
            merges.validate(history, work=work / _REPOSITORIES / history.label)
        header = _header(chosen, now=options.now)
    except ValueError as e:
        parser.error(f'{e}')
    # refuse a commit that is no merge of any history: the run would replay
    # nothing for it, and exit as if the merge showed no difference
    if options.commit:
        held = [
            merge.commit
            for history in told
            for merge in merges.listed(history.checkout / '.git')
        ]
        unknown = [
            commit
            for commit in options.commit
            if not any(known.startswith(commit) for known in held)
        ]
        if unknown:
            parser.error(
                f'--commit names no merge commit of the histories: {unknown!r}.'
            )
    header['registry'] = {id: entry.status for id, entry in entries.items()}
    # v1 against itself under two hash seeds, or v1 against the engine, which
    # also runs on one thread, on every merge or on those of the sample
    reference, *engines = chosen
    seeded = selfcheck._seeded(reference)
    sides = seeded
    lone: list[Side] = []
    if engines:
        sides = [reference, engines[0]]
        lone = [replay.threaded(engines[0])]
    # the cache holds the passes of the first seeded side, which the run of
    # v1 alone stores
    stamped = None
    if options.cache is not None:
        stamped = merges.stamp(oracle.load(), suite.REFERENCE, seeded[0])
        header['cache'] = {**stamped.keyed, 'fingerprint': merges.fingerprint(stamped)}
    # replay each history and write its result file
    options.out.mkdir(parents=True, exist_ok=True)
    failed = False
    errors = 0
    for history in told:
        label = history.label
        started = time.monotonic()
        plan = merges.prepare(history, work=work / _REPOSITORIES / label, at=at)
        # resolve the merges to replay
        picked = list(plan.merges)
        if options.sample is not None:
            picked = merges.sample(picked, options.sample)
        if options.commit:
            picked = [
                merge
                for merge in picked
                if any(merge.commit.startswith(commit) for commit in options.commit)
            ]
        if options.new and (options.cache is not None) and (stamped is not None):
            known = merges.stored(
                plan,
                picked,
                now=options.now,
                store=options.cache,
                stamped=stamped,
            )
            picked = [merge for merge in picked if merge not in known]
        count = len(picked)
        s = 's' if count != 1 else ''
        print(f'{label}: {count} merge{s} of {len(plan.merges)} to replay', flush=True)
        replayed = {}
        tried = merges.run(
            plan=plan,
            merges=picked,
            sides=sides,
            now=options.now,
            second=bool(engines),
            store=options.cache,
            stamped=stamped,
            jobs=options.jobs or os.cpu_count() or 1,
            commands=commands,
            whole=options.whole,
            whole_in=options.whole_sample,
            lone=lone,
            one_in=options.one_thread or 1,
        )
        for done in tried:
            replayed[done.commit] = done
            _save(done.streams, options.out / label / done.commit)
        ordered = [replayed[merge.commit] for merge in picked]
        counts = merges.summary(ordered)
        seconds = round(time.monotonic() - started, 1)
        rows = [
            {**done.report, 'commit': done.commit, 'cached': done.cached}
            | ({'error': done.error} if done.error is not None else {})
            for done in ordered
        ]
        document = {
            **header,
            'history': label,
            'roots': list(history.roots),
            'head': plan.head,
            'history_merges': len(plan.merges),
            'counts': counts,
            'seconds': seconds,
            'merges': rows,
        }
        text = json.dumps(document, indent=2)
        (options.out / f'{label}.json').write_text(text + '\n', encoding='utf-8')
        # print what the merges were, then what is not the expected result
        print(
            f'{label}: {counts["merges"]} merges: {counts["cached"]} from the cache,'
            f' {counts["driven"]} reached the merge driver, {counts["conflicted"]}'
            f' left conflicts, {counts["refused"]} hold a wiki update refused,'
            f' {counts["unconverged"]} hold a wiki one update did not converge;'
            f' {counts["shared"]} of {counts["wikis"]} wikis took the replay of'
            f' the same input; {seconds:.0f} s'
        )
        # a run in which the engine took no case compared v1 with itself
        if commands is not None:
            taken, cases = counts['taken'], counts['cases']
            took = f'took {taken} of {cases} cases'
            if not taken:
                took = f'took none of {cases} cases: nothing is compared'
                failed = failed or bool(cases)
            print(f'{label}: {engines[0].name} {took}')
        print(
            f'{label}: {counts["differing"]} of {counts["merges"]} merges differ,'
            f' {counts["errors"]} ended in an error'
        )
        for done in ordered:
            if done.error is not None:
                print(f'  {done.commit}: error: {done.error}')
            for difference in done.differences:
                line = _line(difference)
                print(f'  {done.commit}: {line}')
            for excused in done.excused:
                line = _line(excused)
                print(f'  {done.commit}: registered: {line}')
        errors += counts['errors']
        # two builds of v1 have nothing registered between them
        if counts['differing'] or (counts['excused'] and not engines):
            failed = True
    # every worker took its repository back, so the folder of the merges is
    # empty: the next run that names it finds it new
    with contextlib.suppress(OSError):
        at.rmdir()
    if errors:
        return 2
    if failed:
        return 1
    shutil.rmtree(work)
    return 0


def _gate(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Run the layers of a gate, time each, and return the exit code."""
    # read the corpora and the sides, which every step reads again
    try:
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
        corpora = config.load_corpora(options.corpora)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the corpora, and those of the loop among them
    labels = options.corpus or list(corpora)
    unknown = [label for label in labels if label not in corpora]
    if unknown:
        parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
    twice = sorted({label for label in labels if labels.count(label) > 1})
    if twice:
        parser.error(f'--corpus names a corpus twice: {twice!r}.')
    if not labels:
        parser.error(f'{options.corpora} declares no corpus.')
    outside = [label for label in options.loop if label not in labels]
    if outside:
        parser.error(f'--loop names {outside!r}, which the gate does not run on.')
    for name in ('fresh', 'sample', 'jobs'):
        value = getattr(options, name)
        if (value is not None) and (value < 1):
            parser.error(f'--{name} must be at least 1, got {value}.')
    # resolve the engine
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        try:
            _sides([options.engine], declared, path=options.sides)
        except ValueError as e:
            parser.error(f'{e}')
    # a gate takes the Rust side's binary as a build of the commit it names
    if options.engine == binary.NAME:
        repo = oracle.load().repo
        differs = binary.changed(repo)
        if differs:
            parser.error(
                f'Side {binary.NAME!r} may be no build of its commit: {repo}'
                f' differs from HEAD at {differs!r}; commit and build first.'
            )
    work = options.work.resolve()
    out = options.out.resolve()
    # the doctored checks run on every corpus while the comparison code is
    # not the one they last passed on every corpus with
    reached = gate.reached()
    recorded = gate.recorded()
    planned = gate.layers(
        options.kind,
        corpora=options.corpora.resolve(),
        labels=labels,
        loop=options.loop,
        work=work,
        out=out,
        cache=options.cache.resolve(),
        engine=options.engine,
        sides=options.sides.resolve() if options.sides is not None else None,
        fresh=options.fresh,
        sample=options.sample,
        jobs=options.jobs,
        now=options.now,
        everywhere=reached != recorded,
    )
    if options.engine is None:
        print(f'{_GATE}: no engine is named: no layer compares two engines', flush=True)
    elif options.kind == gate.FULL:
        where = 'every corpus' if reached != recorded else 'one corpus'
        print(
            f'{_GATE}: doctored checks on the families and {where}: the comparison'
            f' code is {reached}, and {gate.PROVEN.name} records {recorded}',
            flush=True,
        )
    # claim the work folder in one step, so two gates never share one; a gate
    # that failed leaves its trees there
    try:
        work.mkdir(parents=True)
    except FileExistsError:
        parser.error(f'Work folder {work} exists; the gate makes it new.')
    # run each layer, and write the result file again as each one ends
    out.mkdir(parents=True, exist_ok=True)
    document: dict[str, Any] = {
        'gate': options.kind,
        'engine': options.engine,
        'corpora': labels,
        'loop': options.loop,
        'started': dt.datetime.now(dt.UTC).isoformat(timespec='seconds'),
        'host': {'platform': platform.platform(), 'processors': os.cpu_count()},
        'doctored': {'reached': reached, 'recorded': recorded},
        'layers': [],
    }
    codes = []
    for done in gate.run(planned, jobs=options.jobs):
        row = {
            'name': done.layer.name,
            'part': done.layer.part,
            'exit': done.code,
            'seconds': done.seconds,
            'cpu': done.cpu,
            'parallelism': done.parallelism,
            'load': done.load,
            'load_end': done.load_end,
            'steps': [
                {**dataclasses.asdict(timed), 'argv': list(step.argv)}
                for timed, step in zip(done.steps, done.layer.steps)
            ],
        }
        document['layers'].append(row)
        text = json.dumps(document, indent=2)
        (out / f'{_GATE}.json').write_text(text + '\n', encoding='utf-8')
        # print the layer, and each step that did not end as expected
        print(
            f'{done.layer.name} ({done.layer.part}): exit {done.code},'
            f' {done.seconds:.0f} s, {done.cpu:.0f} s of processor time,'
            f' {done.parallelism:.1f} processors, load {done.load:.1f} at its start'
            f' and {done.load_end:.1f} at its end',
            flush=True,
        )
        for timed, step in zip(done.steps, done.layer.steps):
            if timed.code != 0:
                print(f'  {step.name}: exit {timed.code}: {step.log}', flush=True)
        codes.append(done.code)
    code = max(codes)
    if code == 0:
        shutil.rmtree(work, ignore_errors=True)
    return code


def _daily(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Run one day of the daily gate job and return the exit code."""
    # a fresh day clones the corpora; a stored day runs on the clones it kept
    if (options.rerun is None) != (options.commit is None):
        parser.error('--rerun names a stored day and --commit its build: give both.')
    if (options.rerun is None) == (options.corpora is None):
        parser.error('daily takes --corpora, or --rerun and --commit in its place.')
    if (options.jobs is not None) and (options.jobs < 1):
        parser.error(f'--jobs must be at least 1, got {options.jobs}.')
    # NOTE: the cache keys an entry on the instant its merge ran at, so every
    #   day runs at the instant of the gates that fill it, or it finds none
    try:
        document = daily.run(
            repo=options.repo,
            cache=options.cache,
            work=options.work,
            out=options.out,
            engine=options.engine,
            now=_NOW,
            corpora=options.corpora,
            rerun=options.rerun,
            commit=options.commit,
            jobs=options.jobs,
        )
    except ValueError as e:
        parser.error(f'{e}')
    # print the day, and the disk the stored days hold
    status = document['status']
    commit = (document['commit'] or 'no commit')[:12]
    reason = document['reason']
    because = f': {reason}' if reason else ''
    print(f'{_DAILY}: {status} on {commit}{because}')
    count = document['differences']
    print(f'{_DAILY}: {count} differences; result {options.out}')
    # a figure du could not take is None; a fall in free space is an estimate,
    # and may be negative when another process freed disk meanwhile
    disk = document['disk']
    mebibytes = {name: size / 2**20 for name, size in disk.items() if size is not None}
    if 'clones' in mebibytes:
        shown, taken = mebibytes['clones'], mebibytes['taken']
        print(
            f'{_DAILY}: the clones show {shown:,.0f} MiB; the free space of the'
            f' volume changed by {-taken:+z,.0f} MiB while they were made'
        )
    if 'days' in mebibytes:
        days = mebibytes['days']
        print(f'{_DAILY}: the stored days hold {days:,.0f} MiB')
    return daily.CODES[status]


def _formatmap(parser: argparse.ArgumentParser) -> int:
    """Hold the format map to v1 and return the exit code."""
    named = oracle.load()
    try:
        held = formatmap.load()
    except ValueError as e:
        parser.error(f'{e}')
    listing = formatmap.walk(formatmap.sources(named))
    findings = formatmap.check(listing, held)
    for finding in findings:
        print(finding)
    functions = len(listing.functions)
    patterns = len(listing.patterns)
    account = f'{functions} functions and {patterns} pattern texts of v1'
    if findings:
        print(f'{formatmap.PATH.name}: {len(findings)} findings on {account}')
        return 1
    print(f'{formatmap.PATH.name}: covers the {account} at {named.commit[:7]}')
    return 0


def _narration(parser: argparse.ArgumentParser) -> int:
    """Hold the narration table to v1 and return the exit code."""
    named = oracle.load()
    try:
        rows = narration.load()
        commands = [ported.command(entry) for entry in ported.load()]
    except ValueError as e:
        parser.error(f'{e}')
    sites = narration.walk(formatmap.sources(named))
    findings = narration.check(sites, rows, commands=commands)
    for finding in findings:
        print(finding)
    account = f'{len(rows)} rows for the {len(sites)} writes of v1 to stdout'
    if findings:
        print(f'{narration.PATH.name}: {len(findings)} findings on {account}')
        return 1
    print(f'{narration.PATH.name}: holds {account} at {named.commit[:7]}')
    return 0


def _scale(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Write a scale fixture and return the exit code."""
    checkout = options.work.resolve() / f'{_SCALE}-{options.files}-{options.seed}'
    try:
        corpus = scale.generate(checkout, files=options.files, seed=options.seed)
    except ValueError as e:
        parser.error(f'{e}')
    print(f'{corpus.label}: wrote {corpus.checkout / corpus.root}')
    return 0


def _syscalls(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Count the system calls of the Rust side, or record them, and return the exit code."""
    try:
        recorded = syscalls.load(syscalls.PATH)
        engine = binary.side(oracle.load().repo)
        checkout = options.work.resolve() / _SYSCALLS / f'{_SCALE}-{recorded.files}'
        corpus = scale.generate(checkout, files=recorded.files, seed=recorded.seed)
        measured = syscalls.measure(engine, corpus.checkout / corpus.root)
    except (ValueError, RuntimeError) as e:
        parser.error(f'{e}')
    for line in syscalls.lines(recorded, measured):
        print(f'{_SYSCALLS}: {line}')
    if options.write:
        syscalls.write(dataclasses.replace(recorded, counts=measured), syscalls.PATH)
        print(f'{_SYSCALLS}: wrote {syscalls.PATH.name}')
        return 0
    findings = syscalls.judge(recorded, measured)
    for finding in findings:
        print(f'{_SYSCALLS}: {finding}')
    held = f'{len(measured)} counts on {recorded.files} files'
    if findings:
        print(f'{_SYSCALLS}: {len(findings)} findings on {held}')
        return 1
    print(f'{_SYSCALLS}: {syscalls.PATH.name} holds {held}')
    return 0


def _tables(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Hold the character tables to the oracle's interpreter, or write them."""
    named = oracle.load()
    build = named.builds[interpreters.REFERENCE]
    try:
        held = tables.read(oracle.side(named, build.name))
    except ValueError as e:
        parser.error(f'{e}')
    files = f'{tables.RUST.name} and {tables.EXPECTED.name}'
    account = (
        f'{len(tables.TABLES)} tables over {points.LAST + 1:,} code points'
        f' (Unicode {build.unicode})'
    )
    paths = {'rust_path': tables.RUST, 'expected_path': tables.EXPECTED}
    if options.write:
        tables.write(held, unicode=build.unicode, **paths)
        print(f'{files}: wrote {account}')
        return 0
    findings = tables.check(held, unicode=build.unicode, **paths)
    for finding in findings:
        print(finding)
    if findings:
        print(f'{files}: {len(findings)} findings on {account}')
        return 1
    print(f"{files}: hold the oracle's {account}")
    return 0


def _probe(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Compare the functions a probe answers for and return the exit code."""
    # read the format map, the routing table, the sides and the corpora
    try:
        held = formatmap.load()
        routes = routing.load(entries=registry.load(), crates=ported.members())
        crates = ported.load_crates()
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
        corpora = {}
        if options.corpora is not None:
            corpora = config.load_corpora(options.corpora)
        given = []
        if options.requests is not None:
            given = _requests(options.requests)
    except ValueError as e:
        parser.error(f'{e}')
    labels = options.corpus or list(corpora)
    unknown = [label for label in labels if label not in corpora]
    if unknown:
        parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
    if options.pages and (options.corpora is None):
        parser.error(
            '--pages reads the pages of the corpora, and no --corpora is given.'
        )
    if options.fresh and (options.seed is not None):
        parser.error('--fresh draws the seed, and --seed names one.')
    seed = options.seed or 0
    if options.fresh:
        seed = random.SystemRandom().randrange(_SEEDS)
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        names.append(options.engine)
    elif options.every:
        parser.error(
            '--every holds an engine to the format map, and no --engine is named.'
        )
    # refuse the work folder and the corpora, and probe every side, before a
    # test runs
    work = options.work.resolve() / _PROBE
    try:
        chosen = _sides(names, declared, path=options.sides)
        suite.validate(work)
        for label in labels:
            snapshot.validate(corpora[label].checkout, work / label)
        header = _header(chosen, now=_NOW)
    except ValueError as e:
        parser.error(f'{e}')
    del header['now']
    reference, *engines = chosen
    work.mkdir(parents=True)
    # record the calls of v1's format tests, which are cases, under a fixed
    # clock: the draws change the values of those calls, so a stamp of the
    # run's own moment would give one seed other cases on every run
    named = suite.source(oracle.load())
    dispatcher = dispatch.build(work / 'bin', reference=reference)
    recording = record.run(
        named,
        dispatcher,
        work=work / 'record',
        only=record.FORMAT_TESTS,
        clock=_NOW,
    )
    try:
        result = probe.run(
            reference,
            engines[0] if engines else None,
            python=named.python,
            named=held,
            formats=recording.formats,
            corpora=[corpora[label] for label in labels],
            pages=options.pages,
            routes=routes,
            routed=routes,
            cases=options.cases,
            seed=seed,
            only=options.name or (),
            given=given,
            every=options.every,
            crates=crates,
            work=work / 'cases',
        )
    except ValueError as e:
        parser.error(f'{e}')
    except RuntimeError:
        # a run a side stops prints its seed first, which brings its cases back
        print(f'{_PROBE}: seed {seed}, under Python {platform.python_version()}')
        raise
    # a test of v1 that does not pass has made calls no engine is held to
    findings = [
        probe.Finding(item.kind, item.subject)
        for item in recording.tests.findings
        if item.kind != 'unused'
    ]
    findings.extend(result.findings)
    document = {
        **header,
        **result.report,
        'findings': [dataclasses.asdict(finding) for finding in findings],
        'differences': [dataclasses.asdict(item) for item in result.differences],
    }
    options.out.mkdir(parents=True, exist_ok=True)
    path = options.out / f'{_PROBE}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    # print how much was compared, then what is not the expected result
    answering = chosen[-1].name
    functions = result.report['functions']
    counts = {
        source: sum(tally['cases'][source] for tally in functions.values())
        for source in probe.SOURCES
    }
    total = sum(counts.values())
    by_source = ', '.join(f'{count:,} {source}' for source, count in counts.items())
    print(
        f'{_PROBE}: {answering}: {len(functions)} functions, {total:,} cases: {by_source}'
    )
    drawn = f'{options.cases:,} cases drawn for each function'
    print(f'{_PROBE}: seed {seed}, {drawn}, under Python {platform.python_version()}')
    spanned = [tally['matched'] for tally in functions.values() if 'matched' in tally]
    if spanned:
        print(
            f'{_PROBE}: {len(spanned)} patterns among them, {sum(spanned):,} of whose'
            ' cases hold a match'
        )
    waiting = result.report['waiting']
    if waiting:
        print(
            f'{_PROBE}: {len(waiting["functions"])} functions and'
            f' {len(waiting["patterns"])} patterns of the format map wait for'
            f' {answering}, and {len(waiting["routed"])} routed tests, on'
            f' {", ".join(waiting["crates"]) or "no crate"}'
        )
    for label, count in result.report['corpora'].items():
        pages = f', {count["pages"]:,} pages' if options.pages else ''
        print(
            f'{_PROBE}: {label}: {count["files"]:,} files, {count["blocks"]:,}'
            f' blocks, {count["indexes"]:,} indexes{pages}, {count["unread"]:,}'
            f' no text, {count["trees"]:,} paths of its tree'
        )
    for key in ('unheld', 'excused', 'unasked'):
        count = sum(tally[key] for tally in functions.values())
        if count:
            print(f'{_PROBE}: {count:,} cases {key}')
    # the cases that name a drawn zone file, under each class of the file
    zoned: dict[str, int] = {}
    count = 0
    refused = 0
    for tally in functions.values():
        for classes, counts in tally['zone_files'].items():
            count += counts['cases']
            refused += counts['refused']
            for name in classes.split('+'):
                zoned[name] = zoned.get(name, 0) + counts['cases']
    if zoned:
        print(
            f'{_PROBE}: {count:,} cases name a drawn zone file, {refused:,} of them'
            ' one v1 refuses, by class of the file:'
        )
        for name in sorted(zoned, key=lambda name: (-zoned[name], name)):
            print(f'  {name}: {zoned[name]:,}')
    # each function that differs, with the first of its differences
    shown: dict[str, list[probe.Difference]] = {}
    for item in result.differences:
        shown.setdefault(item.case.name, []).append(item)
    for name, tally in functions.items():
        if not tally['differences']:
            continue
        s = 's' if tally['differences'] != 1 else ''
        print(f'{_PROBE}: {name}: {tally["differences"]:,} difference{s}')
        for item in shown[name][:_SHOWN]:
            answers = (
                f'{json.dumps(item.expected)} expected, got {json.dumps(item.got)}'
            )
            parts = (item.case.source, item.case.origin, item.detail or answers)
            line = ': '.join(part for part in parts if part)
            print(f'  {line[:_WIDTH]}')
    for finding in findings:
        line = _line(finding)
        print(f'  {line}')
    count = sum(tally['differences'] for tally in functions.values())
    s = 's' if count != 1 else ''
    print(f'{_PROBE}: {count:,} difference{s}')
    print(f'{_PROBE}: {path}')
    if findings or count:
        return 1
    shutil.rmtree(work, ignore_errors=True)
    return 0


def _requests(path: pathlib.Path) -> list[probe.Case]:
    """Return the requests of a JSON Lines file as given cases.

    Raises:
        ValueError: If a line is no object of a ``name`` and its ``args``.

    """
    cases = []
    with open(path, encoding='utf-8') as handle:
        for number, line in enumerate(handle, start=1):
            try:
                request = json.loads(line)
            except ValueError:
                request = None
            if not (
                isinstance(request, dict)
                and (set(request) == {'name', 'args'})
                and isinstance(request['name'], str)
                and isinstance(request['args'], dict)
            ):
                raise ValueError(
                    f'Line {number} of {path} is no object of a name and its args.'
                )
            origin = f'{path.name}: line {number}'
            cases.append(
                probe.Case(
                    name=request['name'],
                    args=request['args'],
                    source=probe.GIVEN,
                    origin=origin,
                )
            )
    return cases


def _container(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Run a command in the Linux container and return its exit code."""
    # a `--` that parts the command from the options is not part of it
    command = options.argv
    if command[:1] == ['--']:
        command = command[1:]
    try:
        return container.run(command, commit=options.commit, out=options.out)
    except ValueError as e:
        parser.error(f'{e}')


def _contracts(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Check the contracts of a built wheel and sdist and return the exit code."""
    # refuse what would check nothing before anything is installed
    names = options.check or list(contracts.CHECKS)
    twice = sorted({name for name in names if names.count(name) > 1})
    if twice:
        parser.error(f'--check names {twice[0]!r} twice.')
    package = contracts.load(options.wheel, options.sdist)
    # a wheel built over an edit that is not committed carries the commit all
    # the same
    dirty = binary.changed(package.repo)
    if dirty:
        differs = ', '.join(dirty)
        print(f'{_CONTRACTS}: the checkout differs from HEAD at {differs}', flush=True)
    work = options.work.resolve() / _CONTRACTS
    try:
        result = contracts.run(package, work=work, checks=names)
    except ValueError as e:
        parser.error(f'{e}')
    # write the result file and what the installers printed
    tools = {}
    for name in ('git', 'uv'):
        shown = subprocess.run([name, '--version'], capture_output=True, text=True)
        tools[name] = shown.stdout.strip()
    host = {'platform': platform.platform(), 'python': sys.version, **tools}
    document = {'host': host, 'dirty': dirty, **result.report}
    options.out.mkdir(parents=True, exist_ok=True)
    path = options.out / f'{_CONTRACTS}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    _save(result.logs, options.out / _CONTRACTS)
    # print each check, then what does not hold
    failed = {finding.check for finding in result.findings}
    for row in result.report['checks']:
        if row['waits']:
            name = row['name']
            waits = ', '.join(row['waits'])
            print(f'{_CONTRACTS}: {name}: waiting on {waits}')
            continue
        verdict = 'FAILED' if row['name'] in failed else 'passed'
        print(f'{_CONTRACTS}: {row["name"]}: {verdict}, {row["seconds"]} s')
    waiting = [row['name'] for row in result.report['checks'] if row['waits']]
    if waiting:
        names = ', '.join(waiting)
        print(f'{_CONTRACTS}: waiting on a command that is not ported: {names}')
    count = len(result.report['checks'])
    s = 's' if count != 1 else ''
    print(f'{_CONTRACTS}: {count} check{s}: {len(failed)} failed')
    for finding in result.findings:
        line = _line(finding)
        print(f'  {line}')
    if result.findings:
        return 1
    shutil.rmtree(work)
    return 0


def _mdformat(parser: argparse.ArgumentParser, options: argparse.Namespace) -> int:
    """Hold update and the formatter to a fixed point and return the exit code."""
    # read the registry, the sides and the corpora
    try:
        entries = registry.load()
        declared = {}
        if options.sides is not None:
            declared = config.load_sides(options.sides)
        corpora = config.load_corpora(options.corpora)
    except ValueError as e:
        parser.error(f'{e}')
    # resolve the corpora to run on
    labels = options.corpus or list(corpora)
    unknown = [label for label in labels if label not in corpora]
    if unknown:
        parser.error(f'{options.corpora} declares no corpus named {unknown!r}.')
    twice = sorted({label for label in labels if labels.count(label) > 1})
    if twice:
        parser.error(f'--corpus names a corpus twice: {twice!r}.')
    if not labels:
        parser.error(f'{options.corpora} declares no corpus.')
    # resolve the sides: v1, and the engine if the run names one
    names = [suite.REFERENCE]
    if options.engine is not None:
        if options.engine == suite.REFERENCE:
            parser.error(f'--engine names {options.engine!r}, the side v1 runs as.')
        names.append(options.engine)
    try:
        chosen = _sides(names, declared, path=options.sides)
        commands = _ported(options.engine, named=('update',))
    except ValueError as e:
        parser.error(f'{e}')
    # an engine that leaves a write of update to v1 would hold none of its own
    # writes: v1 would write every tree the rules read
    unported = [
        ' '.join(args)
        for args in (['update'], ['update', '--full'])
        if (commands is not None) and (ported.takes(commands, args) is None)
    ]
    if unported:
        parser.error(
            f'{ported.PATH.name} leaves {unported!r} to v1, so the run would hold'
            f' none of the writes of {options.engine!r}.'
        )
    if shutil.which('uv') is None:
        parser.error(f'{_MDFORMAT} needs uv on PATH, for the venv of the formatter.')
    # refuse the work folder and the corpora, and probe every side, before a
    # tree is written
    work = options.work.resolve() / _MDFORMAT
    try:
        fixtures.validate(work)
        for label in labels:
            runner.validate(corpora[label], work=work / _RUNS / label)
        header = _header(chosen, now=options.now)
    except ValueError as e:
        parser.error(f'{e}')
    header['registry'] = {id: entry.status for id, entry in entries.items()}
    # make the formatter's venv
    work.mkdir(parents=True)
    formatter = mdformat.build(work / _FORMATTER)
    header['formatter'] = mdformat.version(formatter)
    # v1 against itself under two hash seeds, or v1 against the engine, which
    # also runs on one thread
    reference, *engines = chosen
    sides = selfcheck._seeded(reference)
    if engines:
        sides = [reference, engines[0], replay.threaded(engines[0])]
    # run each corpus and write its result file
    options.out.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    failed = []
    for label in labels:
        # run the corpus and write its result file
        trial = mdformat.run(
            corpus=corpora[label],
            sides=sides,
            formatter=formatter,
            work=work / _RUNS,
            now=options.now,
            second=bool(engines),
            commands=commands,
        )
        _formatted(trial)
        differences = [dataclasses.asdict(item) for item in trial.result.differences]
        document = {
            **header,
            **trial.result.report,
            'runs': trial.runs,
            'findings': [dataclasses.asdict(item) for item in trial.findings],
            'differences': differences,
            'excused': [dataclasses.asdict(item) for item in trial.result.excused],
            'seconds': trial.seconds,
        }
        text = json.dumps(document, indent=2)
        (options.out / f'{label}.json').write_text(text + '\n', encoding='utf-8')
        _save(trial.result.streams, options.out / label)
        # a corpus that failed keeps its trees: its checkout may move on
        if trial.failed:
            failed.append(label)
        else:
            runner.discard(trial.plan)
    # the control: v1 against a copy of itself whose update undoes the formatter
    control = None
    if not engines:
        passed, trial = mdformat.control(
            base=reference,
            formatter=formatter,
            work=work / _CONTROL,
            now=options.now,
        )
        verdict = 'reported' if passed else 'FAILED'
        print(f'{_MDFORMAT}: control: {verdict}')
        if not passed:
            _formatted(trial)
            _save(trial.result.streams, options.out / _CONTROL)
        differences = [dataclasses.asdict(item) for item in trial.result.differences]
        control = {
            'passed': passed,
            'findings': [dataclasses.asdict(item) for item in trial.findings],
            'differences': differences,
        }
    # write the result file of the run, and print how much ran
    seconds = round(time.monotonic() - started, 1)
    document = {
        **header,
        'corpora': labels,
        'control': control,
        'failed': failed,
        'seconds': seconds,
    }
    path = options.out / f'{_MDFORMAT}.json'
    path.write_text(json.dumps(document, indent=2) + '\n', encoding='utf-8')
    on = 'corpora' if len(labels) != 1 else 'corpus'
    print(f'{_MDFORMAT}: {len(failed)} of {len(labels)} {on} failed, {seconds:.0f} s')
    if failed or ((control is not None) and not control['passed']):
        return 1
    shutil.rmtree(work)
    return 0


def _formatted(trial: mdformat.Trial) -> None:
    """Print what the formatter did on each run of a corpus, and what the run found."""
    label = trial.label
    for stage, rows in trial.runs.items():
        for name, row in rows.items():
            listed = ', '.join(f'{len(row[kind])} {kind}' for kind in mdformat.LISTED)
            print(
                f'{label} {stage} {name}: the formatter changed {row["formatted"]}'
                f' of {row["files"]} files, {len(row["reformatted"])} that update'
                f' wrote; {listed}, {len(row["refused"])} refused'
            )
    count = len(trial.result.differences)
    s = 's' if count != 1 else ''
    found = len(trial.findings)
    ss = 's' if found != 1 else ''
    print(f'{label}: {count} difference{s}, {found} finding{ss}')
    for difference in trial.result.differences:
        line = _line(difference)
        print(f'  {line}')
    for excused in trial.result.excused:
        line = _line(excused)
        print(f'  registered: {line}')
    for finding in trial.findings:
        fields = dataclasses.astuple(finding)
        line = ': '.join(field for field in fields if field)
        print(f'  {line}')


def _sides(
    names: Sequence[str],
    declared: Mapping[str, Side],
    *,
    path: Optional[pathlib.Path],
) -> list[Side]:
    """Return the sides ``names``: declared in the sides file, or built in.

    The v1 sides of ``oracle.toml`` and the Rust side are built in.

    Args:
        names: The names a run gives its sides.
        declared: The sides the file at ``path`` declares, by name.
        path: The sides file, if the run names one.

    Raises:
        ValueError: If the file declares a side under the name of a v1 side
            of ``oracle.toml`` or of the Rust side, if no side has one of
            the names, if a v1 side is not what ``oracle.toml`` names, or
            if the Rust side is not built.

    """
    named = oracle.load()
    taken = sorted(set(declared) & set(named.builds))
    if taken:
        raise ValueError(
            f'{path} declares {taken!r}, which {named.path.name} names as v1 sides.'
        )
    if binary.NAME in declared:
        raise ValueError(f'{path} declares {binary.NAME!r}, the name of the Rust side.')
    result = []
    for name in names:
        if name in declared:
            result.append(declared[name])
        elif name in named.builds:
            result.append(oracle.side(named, name))
        elif name == binary.NAME:
            result.append(binary.side(named.repo))
        else:
            raise ValueError(f'No side is named {name!r}.')
    return result


def _matrix(
    corpus: Corpus,
    sides: Sequence[Side],
    *,
    work: pathlib.Path,
    options: argparse.Namespace,
    commands: Optional[Sequence[str]] = None,
    again: Optional[Side] = None,
    base: Optional[Side] = None,
) -> tuple[dict[str, Any], bool, bool]:
    """Run the matrix on one corpus and save the streams that differ.

    The run passes with no difference, and with no excused command unless
    ``--registered`` or ``--engine`` says the second side is an engine. An
    engine takes the cases of ``commands``, and a run in which it took no
    case does not pass.

    With ``again``, v1 under the second hash seed, the run holds the clean
    check, and with ``--doctored`` the doctored checks of ``base`` too. The
    run is sound when they pass: a corpus whose v1 differs from itself, or
    on which the harness misses a doctored difference, proves nothing about
    an engine.

    Returns:
        The result file's document, whether the run passed, and whether it
        is sound.

    """
    plan = runner.prepare(corpus, work=work, seed=options.seed)
    records: dict[str, compare.Run] = {}
    each = selfcheck._recorder(records) if options.doctored else None
    result = runner.run(
        plan=plan,
        sides=sides,
        now=options.now,
        only=options.stage,
        keep=options.keep,
        commands=commands,
        each=each,
        again=again,
    )
    checks = []
    if options.doctored:
        checks = selfcheck.checks(plan, base, records, now=options.now)
    sound = not (result.clean or result.clean_excused)
    sound = sound and all(check.passed for check in checks)
    if sound and not options.keep:
        runner.discard(plan)
    _save(result.streams, options.out / corpus.label)
    # print and record the clean check and the doctored checks, which say
    # whether the corpus's other results count
    document = dict(result.report)
    if again is not None:
        document['clean'] = _clean(corpus.label, result)
    if options.doctored:
        document['checks'] = _checked(corpus, checks, out=options.out)
    # print the differences and the searches that found nothing
    count = len(result.differences)
    s = 's' if count != 1 else ''
    print(f'{corpus.label}: {count} difference{s}')
    for difference in result.differences:
        line = _line(difference)
        print(f'  {line}')
    for excused in result.excused:
        line = _line(excused)
        print(f'  registered: {line}')
    for name in _no_hits(result.report):
        print(f'  found nothing: {name}')
    second = options.registered or (options.engine is not None)
    passed = (not result.differences) and (second or not result.excused)
    # print how much of each stage the engine took
    if commands is not None:
        lines, took = _taken(result.report, sides[1].name)
        for line in lines:
            print(f'  {line}')
        passed = passed and bool(took)
    return document, passed, sound


def _selfcheck(
    corpus: Corpus,
    base: Side,
    *,
    work: pathlib.Path,
    options: argparse.Namespace,
) -> tuple[dict[str, Any], bool]:
    """Run the self-check, or the registry check, on one corpus.

    The streams of a failed check are saved.
    """
    if options.command == 'registry':
        checks = selfcheck.registry(corpus, base, work=work, now=options.now)
    else:
        checks = selfcheck.run(
            corpus=corpus,
            base=base,
            work=work,
            now=options.now,
            seed=options.seed,
        )
    rows = _checked(corpus, checks, out=options.out)
    document = {'corpus': corpus.label, 'checks': rows}
    return document, all(check.passed for check in checks)


def _clean(label: str, result: runner.Result) -> dict[str, Any]:
    """Print the clean check of the tree ``label`` names, and return its record."""
    passed = not (result.clean or result.clean_excused)
    verdict = 'passed' if passed else 'FAILED'
    print(f'{label}: clean: {verdict}')
    for difference in result.clean:
        line = _line(difference)
        print(f'  {line}')
    for excused in result.clean_excused:
        line = _line(excused)
        print(f'  registered: {line}')
    return {
        'passed': passed,
        'found': [dataclasses.asdict(item) for item in result.clean],
        'excused': [dataclasses.asdict(item) for item in result.clean_excused],
    }


def _checked(
    corpus: Corpus,
    checks: Sequence[selfcheck.Check],
    *,
    out: pathlib.Path,
) -> list[dict[str, Any]]:
    """Print the checks of one corpus, save a failed one's streams, and return the rows."""
    rows = []
    for check in checks:
        # print the verdict and what the check found
        verdict = 'passed' if check.passed else 'FAILED'
        print(f'{corpus.label}: {check.name}: {verdict}')
        for difference in check.found:
            line = _line(difference)
            print(f'  {line}')
        for excused in check.excused:
            line = _line(excused)
            print(f'  registered: {line}')
        for name in _no_hits(check.report):
            print(f'  found nothing: {name}')
        if not check.passed:
            _save(check.streams, out / corpus.label / check.name)
        # record the check in the result file
        row = {
            'name': check.name,
            'passed': check.passed,
            'expected': [dataclasses.asdict(item) for item in check.expected],
            'found': [dataclasses.asdict(item) for item in check.found],
            'registered': [dataclasses.asdict(item) for item in check.registered],
            'excused': [dataclasses.asdict(item) for item in check.excused],
            'run': check.report,
        }
        rows.append(row)
    return rows


def _save(streams: Mapping[str, bytes], folder: pathlib.Path) -> None:
    """Write each stream to its file below ``folder``."""
    for name, stream in streams.items():
        target = folder / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(stream)


def _line(
    difference: Union[
        Difference,
        Excused,
        replay.Finding,
        contracts.Finding,
        probe.Finding,
    ],
) -> str:
    """Return one difference, excused command or finding as a line of the summary.

    A path may hold bytes that are no valid UTF-8, which a string carries as
    lone surrogates and no stream prints: the line spells each as an escape.
    """
    fields = dataclasses.astuple(difference)
    line = ': '.join(field for field in fields if field)
    return line.encode('utf-8', 'backslashreplace').decode('utf-8')


def _ported(
    engine: Optional[str],
    named: Sequence[str] = COMMANDS,
) -> Optional[tuple[str, ...]]:
    """Return the ported commands a run with the second engine ``engine`` routes by.

    ``None`` for a run with no second engine, whose sides each take every
    case, and for an engine that is a v1 side of the oracle file: it holds
    every command of v1, and the list states what the port holds.

    Args:
        engine: Name of the second engine, or ``None``.
        named: The commands the cases of the run name: those of the
            matrix unless the caller says.

    Raises:
        ValueError: If the list breaks a rule of
            :func:`parity.ported.load`, or if it lists none of ``named``:
            no case would reach the engine.

    """
    if (engine is None) or (engine in oracle.load().builds):
        return None
    commands = ported.load()
    if not any(ported.command(entry) in named for entry in commands):
        listed = ', '.join(named)
        raise ValueError(
            f'{ported.PATH.name} lists none of the commands {listed}, so no case'
            f' would reach {engine!r}.'
        )
    return commands


def _taken(report: Mapping[str, Any], engine: str) -> tuple[list[str], int]:
    """Return a line for each stage of a run with a second engine, and its count.

    A line says how many cases of the stage the engine took. A stage in
    which it took none ran v1 on every side, and its line says that
    nothing was compared there. The count is the cases the engine took
    in the whole run: a run of none proved nothing about it, and its
    last line says so.
    """
    lines = []
    took = 0
    for stage in report['stages']:
        name, held = stage['name'], stage['engine']['took']
        cases = held + len(stage['engine']['left'])
        took += held
        line = f'{name}: {engine} took {held} of {cases} cases'
        if not held:
            line = f'{name}: not compared: {engine} took none of {cases} cases'
        lines.append(line)
    if not took:
        lines.append(f'unused: side {engine} took no case')
    return lines, took


def _no_hits(report: Mapping[str, Any]) -> list[str]:
    """Return the cases built to find something that found nothing, by stage."""
    result = []
    for stage in report['stages']:
        label = stage['name']
        result.extend(f'{label}: {name}' for name in stage['no_hit'])
    return result


def _header(sides: Sequence[Side], *, now: str) -> dict[str, Any]:
    """Return what a result file records about the host and the sides.

    A Rust side whose checkout differs from its commit is printed too.
    """
    # read the host's git under the caller's environment; a host with no
    # system config file records none
    git = snapshot._git(['--version'], check=False) or ''
    system = snapshot._git(['config', '--system', '--list'], check=False) or ''
    host = {
        'platform': platform.platform(),
        'python': sys.version,
        'sqlite': sqlite3.sqlite_version,
        'git': git,
        'git_system_config': system.splitlines(),
    }
    records = [_side_record(item, now=now) for item in sides]
    # say so when the Rust side's binary may be no build of the commit it names
    for record in records:
        if record.get('dirty'):
            differs = ', '.join(record['dirty'])
            name = record['name']
            print(f'{name}: the checkout differs from HEAD at {differs}', flush=True)
    return {'host': host, 'now': now, 'sides': records}


def _versions(header: Mapping[str, Any], sides: Sequence[Side]) -> dict[str, str]:
    """Return the version each side of a run states, by its name.

    A side's version is the one its identity states, or, for a declared
    side that states none, what its ``--version`` printed. The first side
    of the run is v1's; each later one runs the last side ``header``
    records under another hash seed or on one thread, and states its
    version.
    """
    stated = [
        record['identity'].get('version', record['version'])
        for record in header['sides']
    ]
    first, *later = sides
    return {first.name: stated[0], **{item.name: stated[-1] for item in later}}


def _side_record(item: Side, *, now: str) -> dict[str, Any]:
    """Return one side's argv, variables, identity, version and description.

    The record of the Rust side also holds ``dirty``: the paths that differ
    from the commit among those its build reads. With none, a binary that
    is not stale is a build of that commit.

    Raises:
        ValueError: If the side's ``--version`` does not start, fails or
            prints nothing (such a side runs no wiki command, and two of
            them would fail every case alike), if the side does not prove
            it is the engine it names, or if its ``describe`` command does
            not start or fails.

    """
    described = None
    # run the side's --version and its describe command under a scratch home
    with tempfile.TemporaryDirectory() as tmp:
        home = pathlib.Path(tmp)
        env = side.environment(item, home, now=now)
        try:
            probe = side.run(item, ['--version'], cwd=home, env=env)
        except OSError as e:
            raise ValueError(f'Side {item.name!r} does not start: {e}') from e
        if item.describe:
            try:
                described = subprocess.run(
                    item.describe,
                    cwd=home,
                    env=env,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                )
            except OSError as e:
                raise ValueError(
                    f'Side {item.name!r}: describe does not start: {e}'
                ) from e
    # refuse a side that runs no wiki command
    version = probe.stdout.decode('utf-8', 'replace').strip()
    if (probe.code != 0) or not version:
        error = probe.stderr.decode('utf-8', 'replace').strip()
        raise ValueError(
            f'Side {item.name!r} does not start: --version exited'
            f' {probe.code} and printed {version!r} ({error!r} on stderr).'
        )
    # refuse a side that is not the engine it names
    if not probe.identity:
        expected = dict(item.identity)
        raise ValueError(
            f'Side {item.name!r} is not the engine it names: --version left'
            f' no identity record of {expected!r}.'
        )
    # refuse a describe command that fails
    if (described is not None) and (described.returncode != 0):
        error = described.stderr.strip()
        raise ValueError(
            f'Side {item.name!r}: describe exited {described.returncode}'
            f' ({error!r} on stderr).'
        )
    record = {
        'name': item.name,
        'argv': list(item.argv),
        'env': dict(item.env),
        'notice': item.notice,
        'identity': dict(item.identity),
        'version': version,
        'describe': described.stdout.strip() if described is not None else None,
    }
    # the commit of the Rust side's identity says nothing of an edit that is
    # not committed
    if item.name == binary.NAME:
        record['dirty'] = binary.changed(oracle.load().repo)
    return record


if __name__ == '__main__':
    sys.exit(main())
