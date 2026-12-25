//! The `new` command: the index of a folder, written with an authored desc
//! and content, and wired into the wiki by a sweep of its parent.

use std::ffi::OsString;

use clap::Args;
use clap::builder::OsStringValueParser;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::new;
use wiki_core::root::Inside;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::Listing;
use wiki_pytext::path;

use crate::app::condense;
use crate::app::condense::Summary;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root;
use crate::app::root::RootArgs;
use crate::config::Config;
use crate::interrupt::Interrupt;

/// The arguments of `new`.
#[derive(Debug, Args)]
#[command(
    about = "Create an indexed folder with an authored desc and content",
    long_about = "Create an indexed folder and update its parent's entire subtree\n\n\
        Supply both a description and overview text. The parent must already have an index. \
        The folder can be new or contain files without an index.\n\n\
        For a top-level folder this updates the entire wiki, including other pending page \
        adoptions and link removals."
)]
pub(crate) struct NewArgs {
    // Validate UTF-8 after checking the root option so errors stay in order.
    #[arg(
        value_parser = OsStringValueParser::new(),
        help = "Folder to create and index (relative path below the wiki root)"
    )]
    name: OsString,
    #[command(flatten)]
    root: RootArgs,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new(),
        help = "Authored description for the index frontmatter"
    )]
    desc: OsString,
    #[arg(
        long,
        allow_hyphen_values = true,
        value_parser = OsStringValueParser::new(),
        help = "Authored content for the section below the *** delimiter"
    )]
    content: OsString,
}

/// Creates an index and updates its parent's subtree.
pub(crate) fn run(
    output: &mut Output,
    args: &NewArgs,
    config: &Config,
    interrupt: &Interrupt,
    context: Context<'_>,
    pinned: Option<i64>,
) -> Result<CommandOutcome, CommandError> {
    let path = args.root.checked_path()?;
    let name = utf8("NAME", &args.name)?;
    let desc = utf8("--desc", &args.desc)?;
    let content = utf8("--content", &args.content)?;
    let resolved = root::resolve(output, config, path, Inside::Refuse, context)?;
    let links = TrackedLinks::new(&config.git, context);
    resolved.refuse_linked(Writes::Cache, &links)?;
    let settings = config.settings(resolved.root);
    let mut listing = Listing::from_settings(&settings, &config.git);
    let Run {
        result,
        mut notices,
    } = new::new(
        &mut listing,
        &settings,
        name,
        desc,
        content,
        pinned,
        context,
    );
    let stopped = matches!(result, Err(new::NewError::Interrupted(_)));
    condense::print(output, interrupt, || {
        condense::grouped(condense::reported(&mut notices, stopped), Summary::New)
    })?;
    let created = result?;
    output.status(&format!("Created {}.", path::diagnostic(created.as_str())))?;
    Ok(CommandOutcome::Success)
}

/// A name, description or body will become part of a UTF-8 file.
fn utf8<'v>(option: &'static str, value: &'v OsString) -> Result<&'v str, CommandError> {
    value.to_str().ok_or(CommandError::NotUtf8 { option })
}
