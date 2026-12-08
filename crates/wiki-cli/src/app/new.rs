//! The `new` command: the index of a folder, written with an authored desc
//! and content, and wired into the wiki by a sweep of its parent.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use signal_hook::consts::SIGTERM;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::new;
use wiki_core::notice::Notice;
use wiki_core::root::Inside;
use wiki_core::settings::Settings;
use wiki_core::walk::Listing;
use wiki_core::walk::PatternSource;

use crate::app::clock;
use crate::app::condense;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `new`.
#[derive(Debug, Args)]
#[command(
    about = "Create an indexed folder with an authored desc and content.",
    long_about = "Create an indexed folder with an authored desc and content.\n\n\
        The generator for deliberate index creation: it refuses to emit without both \
        inputs, since descriptions and content are authored, never auto-stubbed -- a \
        mechanically generated adoption lands lint-complete instead of hiding a \
        hand-fill step. Creates the folder when missing (an existing folder of raw \
        files is the expected shape; the parent must already be indexed), writes its \
        _index.md carrying the desc and content, and runs a scoped update on the \
        parent folder so the new row -- desc included -- wires in the same pass. The \
        sweep covers the parent's whole subtree (the entire wiki for a top-level \
        folder), so pending maintenance in that scope -- adoptions, prunes -- lands in \
        the same run."
)]
pub(crate) struct NewArgs {
    // The name and the two inputs are taken as given, so one that is not
    // UTF-8 is refused in v1's words once the options are checked.
    #[arg(
        value_parser = OsStringValueParser::new(),
        help = "Folder to create and index (relative path below the wiki root)."
    )]
    name: OsString,
    // An empty value is taken, so the command refuses it in v1's words.
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to the enclosing wiki root (the \
            ancestor declaring .wiki/settings.json, else the outermost _index.md \
            chain), else {cwd}/wiki/."
    )]
    path: Option<PathBuf>,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new(),
        help = "Authored description for the index frontmatter."
    )]
    desc: OsString,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new(),
        help = "Authored content for the section below the *** delimiter."
    )]
    content: OsString,
}

/// Runs the `new` command: writes the index of the folder the name names
/// and sweeps its parent, then says which index it made, as v1 does.
///
/// The arguments are checked in v1's order, before the wiki is found: an
/// empty `--path`, then the name, `--desc` and `--content`, each refused
/// where it is not UTF-8, since each lands in a file every writer encodes
/// as UTF-8. A `--path` inside a wiki is refused, as the name is read from
/// the wiki's root. The sweep's notices print on stderr before the index's
/// path or the failure, condensed as a write's. Where a kind that changes no
/// file is counted, a closing line names the check that lists each notice,
/// unless the only such kind is the files edited during the run: only a
/// write meets those, and their count line names its own remedy. After
/// SIGTERM it prints no notices, since SIGTERM ends v1 before it prints the
/// notices it holds.
pub(crate) fn run(
    output: &mut Output,
    args: &NewArgs,
    config: &Config,
    interrupt: &Interrupt,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    root::refuse_empty_path(args.path.as_deref())?;
    let name = utf8("NAME", &args.name)?;
    let desc = utf8("--desc", &args.desc)?;
    let content = utf8("--content", &args.content)?;
    let resolved = root::resolve(
        output,
        config,
        args.path.as_deref(),
        Inside::Refuse,
        context,
    )?;
    let settings = Settings::new(resolved.root.clone(), config.tzpath.clone());
    let mut listing = Listing::new(
        resolved.root,
        PatternSource::Settings(&settings),
        &config.git,
    );
    let pinned = clock::pinned_now(config)?;
    let Run { result, notices } = new::new(
        &mut listing,
        &settings,
        name,
        desc,
        content,
        pinned,
        context,
    );
    // NOTE: v1 holds the notices until the command ends, which SIGTERM, with
    // no handler in v1, never lets it reach.
    let lines = if interrupt.signal() == Some(SIGTERM) {
        Vec::new()
    } else {
        condense::condense(
            &notices,
            condense::CHECK_POINTER,
            |notice| matches!(notice, Notice::WriteSkip { .. }),
            false,
        )
    };
    for line in lines {
        output.notice(&line)?;
    }
    let created = result?;
    output.status(&format!("Created {created}."))?;
    Ok(CommandOutcome::Success)
}

/// Returns `value`, the argument `option` names, as text.
///
/// # Errors
///
/// Returns [`CommandError::NotUtf8`] where it is not UTF-8.
fn utf8<'v>(option: &'static str, value: &'v OsString) -> Result<&'v str, CommandError> {
    value.to_str().ok_or(CommandError::NotUtf8 { option })
}
