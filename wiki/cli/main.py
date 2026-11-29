"""Command-line interface for ``wiki``."""

from __future__ import annotations

from typing import Any

import typer

from . import cmd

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
    app()


if __name__ == '__main__':
    cli()
