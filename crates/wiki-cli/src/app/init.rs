//! Wiki creation and setup for `init`.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use clap::Args;
use clap::builder::OsStringValueParser;
use clap::builder::TypedValueParser as _;
use wiki_core::Context;
use wiki_core::Run;
use wiki_core::init;
use wiki_core::init::InitOptions;
use wiki_core::merge_driver;
use wiki_core::obsidian;
use wiki_core::root;
use wiki_core::settings::SETTINGS;
use wiki_core::tracked;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::INDEX;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;
use wiki_pytext::path;

use crate::app::config as setup;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root as app_root;
use crate::config::Config;

/// The wiki folder under the project when `--path` is omitted.
const DEFAULT_WIKI_NAME: &str = "wiki";

/// The arguments of `init`.
#[derive(Debug, Args)]
#[command(
    about = "Initialize a wiki with a root _index.md file",
    long_about = "Initialize a wiki with a root _index.md file\n\n\
        The wiki name defaults to the project (cwd) name, or the --path folder name. By \
        default the naming policy is lenient (only structural characters, a leading \
        dot, and the reserved _index stem are rejected); stricter rules are opt-in per \
        wiki via naming.validate in .wiki/settings.json, which --settings seeds at \
        creation. The wiki is created at {cwd}/wiki/ when no --path is given. An \
        existing wiki keeps its settings: when --settings names something else, one \
        stderr line says it was not applied, and the exit code stays 0."
)]
pub(crate) struct InitArgs {
    // Path errors take precedence over a non-UTF-8 name.
    #[arg(
        value_name = "name",
        value_parser = OsStringValueParser::new(),
        help = "Wiki name (must satisfy the configured naming policy, lenient by \
            default). Defaults to the project (cwd) name, or the --path folder name"
    )]
    name: Option<OsString>,
    // The command supplies the diagnostic for an empty path.
    #[arg(
        long,
        value_parser = OsStringValueParser::new().map(PathBuf::from),
        help = "Wiki root directory. Defaults to {cwd}/wiki/"
    )]
    path: Option<PathBuf>,
    #[arg(
        long,
        help = "Initial .wiki/settings.json contents, as a JSON object (e.g. {\"naming\": \
            {\"validate\": [\"ascii\", \"identifier\"]}})"
    )]
    settings: Option<String>,
}

impl InitArgs {
    /// Names an explicit wiki after the resolved folder and a default wiki
    /// after its project. A nonempty argument overrides either name.
    fn destination(
        &self,
        config: &Config,
        context: Context<'_>,
    ) -> Result<(PathBuf, String), CommandError> {
        app_root::refuse_empty_path(self.path.as_deref())?;
        let name_for = |folder: &Path| {
            self.name
                .as_deref()
                .filter(|name| !name.is_empty())
                .or_else(|| folder.file_name())
                .unwrap_or_default()
                .to_str()
                .map(str::to_owned)
                .ok_or(CommandError::NotUtf8 { option: "NAME" })
        };
        if let Some(path) = &self.path {
            let path = root::resolve_wiki_root(Some(path), &[], &config.places(), context)?;
            let name = name_for(&path)?;
            Ok((path, name))
        } else {
            let cwd = app_root::cwd(config)?;
            Ok((cwd.join(DEFAULT_WIKI_NAME), name_for(cwd)?))
        }
    }
}

/// Initializes a wiki unless the root already has a regular index file.
pub(crate) fn run(
    output: &mut Output,
    args: &InitArgs,
    config: &Config,
    context: Context<'_>,
    pinned: Option<i64>,
) -> Result<CommandOutcome, CommandError> {
    let (path, name) = args.destination(config, context)?;
    let seed = args.settings.as_deref().map(parse_settings).transpose()?;

    // A default wiki folder can link into another wiki or repository.
    let places = config.places();
    let resolved = root::resolve_wiki_root(Some(&path), &[], &places, context)?;
    root::refuse_nested_init(&resolved, &places)?;
    root::refuse_hook(&resolved)?;
    if fs::symlink_metadata(resolved.join(INDEX)).is_ok_and(|metadata| metadata.is_file()) {
        output.status(&format!(
            "Wiki already initialized at: {}",
            path::diagnostic(&path)
        ))?;
        warn_unapplied_settings(output, &resolved, seed, config)?;
        return Ok(CommandOutcome::Success);
    }

    // Check every destination against the same listing of tracked links
    // before creating the wiki or installing the vault.
    let wiring = setup::prepare_wiring(&config.git, &resolved, context)?;
    let offline = setup::offline_mode(config);
    let links = TrackedLinks::new(&config.git, context);
    let named = root::named_paths(args.path.as_deref(), &path, &places, config.pwd.as_deref())?;
    tracked::refuse_linked_wiki(&links, &named, &resolved, Writes::Cache)?;
    obsidian::check_vault(&resolved, offline, &links)?;

    let Run { result, notices } = init::init(
        &config.git,
        &resolved,
        InitOptions {
            name: &name,
            seed: seed.clone(),
            offline,
            tzpath: config.tzpath.clone(),
            pinned,
        },
        context,
    );
    for notice in &notices {
        output.event(notice)?;
    }
    result?;

    let warnings = setup::update_vault(output, config, &resolved, offline, context)?;
    let wiring = merge_driver::write_wiring(&config.git, wiring.as_ref(), context);
    if let Ok(skipped) = &wiring {
        output.status(&format!("Initialized wiki at: {}", path::diagnostic(&path)))?;
        warn_unapplied_settings(output, &resolved, seed, config)?;
        for line in skipped {
            output.warning(line)?;
        }
    }
    // The vault step has already run, even when Git could not finish setup.
    for warning in &warnings {
        output.warning(warning)?;
    }
    wiring?;
    if warnings.is_empty() {
        output.terminal_hint(setup::OBSIDIAN_HINT)?;
    }
    Ok(CommandOutcome::Success)
}

/// Parses `--settings` with the same strict reader as a settings file.
///
/// # Errors
///
/// Returns [`CommandError::InvalidSettings`] for invalid JSON and
/// [`CommandError::SettingsNotObject`] for a non-object value.
fn parse_settings(value: &str) -> Result<Vec<(String, Value)>, CommandError> {
    match json::strict_loads(value) {
        Ok(Value::Dict(members)) => Ok(members),
        Ok(_) => Err(CommandError::SettingsNotObject),
        Err(error) => Err(CommandError::InvalidSettings {
            reason: error.to_string(),
        }),
    }
}

/// Warns when a successful `init` left different, missing or unreadable settings.
///
/// Compare sorted JSON so spacing and key order do not affect the result.
fn warn_unapplied_settings(
    output: &mut Output,
    root: &Path,
    seed: Option<Vec<(String, Value)>>,
    config: &Config,
) -> Result<(), CommandError> {
    let Some(seed) = seed else {
        return Ok(());
    };
    let options = DumpOptions {
        sort_keys: true,
        ..DumpOptions::default()
    };
    let sorted = |members| json::dumps(&Value::Dict(members), options);
    if root.join(SETTINGS).is_file()
        && let Ok(current) = config.settings(root.to_path_buf()).file()
        && sorted(current.to_vec()) == sorted(seed)
    {
        return Ok(());
    }
    output.warning(&format!(
        "--settings was not applied: init leaves the settings of the wiki at {} as they \
        are.",
        path::diagnostic(root)
    ))?;
    Ok(())
}
