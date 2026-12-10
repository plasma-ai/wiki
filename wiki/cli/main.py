"""Command-line interface for ``wiki``."""

from __future__ import annotations

import signal
import sys
from typing import Any

import typer

from . import cmd
from .utils import _point_at_null_device, _Terminated, guard_sigterm, guard_stderr

__all__ = ['cli']


def cli(**kwargs: Any) -> None:
    """Run the ``wiki`` CLI."""
    # construct app
    kwargs.setdefault('rich_markup_mode', None)
    kwargs.setdefault('pretty_exceptions_enable', False)
    # NOTE: without the color setting, a write to a pipe or a file drops the
    #   escape sequences a page holds, and the output is not the page's bytes;
    #   --help leads the help names because a usage error points at the first
    context_settings = {
        'color': True,
        'help_option_names': ['--help', '-h'],
    }
    kwargs.setdefault('context_settings', context_settings)
    app = typer.Typer(name='wiki', **kwargs)
    # version callback
    cmd.version(app)
    # wiki commands
    cmd.install(app)
    cmd.init(app)
    cmd.config(app)
    cmd.trust(app)
    cmd.read(app)
    cmd.search(app)
    cmd.match(app)
    cmd.update(app)
    cmd.new(app)
    cmd.lint(app)
    cmd.map(app)
    cmd.merge(app)
    # run app
    stdout = sys.stdout
    guard_stderr()
    guard_sigterm()
    try:
        app()
    except _Terminated:
        # the run has unwound, its temp files removed: end by the signal, as
        # SIGTERM with no handler ends the process
        signal.raise_signal(signal.SIGTERM)
    except SystemExit:
        # typer's own closed-pipe path wraps stdout to quiet the exit flush,
        # and the wrapper of a stdout closed at startup (None) fails that flush
        if stdout is None:
            sys.stdout = None
        raise
    except BrokenPipeError:
        # a usage error that meets stderr's closed pipe ends the run with 1,
        # as typer ends one whose other lines meet it
        raise SystemExit(1) from None
    except OSError:
        # help or the version that stdout refuses (typer handles only a closed
        # pipe) ends the run with 1 too: a stream that refused the text still
        # holds it, so it refuses it again, and the null device takes it so
        # the interpreter's flush at exit stays quiet
        if sys.stdout is not None:
            try:
                sys.stdout.flush()
            except OSError:
                _point_at_null_device(sys.stdout)
                raise SystemExit(1) from None
        raise


if __name__ == '__main__':
    cli()
