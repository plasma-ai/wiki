//! The `init` command: a wiki made at a folder, with its Obsidian config and
//! the wiring of git's merge driver.

use std::ffi::OsStr;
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
use wiki_core::root::Places;
use wiki_core::root::ResolveRootError;
use wiki_core::settings::SETTINGS;
use wiki_core::settings::Settings;
use wiki_core::tracked;
use wiki_core::tracked::TrackedLinks;
use wiki_core::tracked::Writes;
use wiki_core::walk::INDEX;
use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Value;
use wiki_pytext::path;

use crate::app::clock;
use crate::app::outcome::CommandError;
use crate::app::outcome::CommandOutcome;
use crate::app::output::Output;
use crate::app::root as app_root;
use crate::config::Config;

/// The folder a project's wiki is made in, below the working folder.
const DEFAULT_WIKI_NAME: &str = "wiki";

/// The manual step of the Obsidian setup: Obsidian holds community plugins
/// behind its Restricted Mode.
pub(crate) const OBSIDIAN_SETUP_HINT: &str = "In Obsidian: Settings -> Community plugins -> \
    turn off Restricted Mode, then enable Front Matter Title and Wiki Root Links if needed.";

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
    // The name is taken as given, so one that is not UTF-8 is refused in
    // v1's words once the root is found.
    #[arg(
        value_name = "name",
        value_parser = OsStringValueParser::new(),
        help = "Wiki name (must satisfy the configured naming policy, lenient by \
            default). Defaults to the project (cwd) name, or the --path folder name"
    )]
    name: Option<OsString>,
    // An empty value is taken, so the command refuses it in v1's words.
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

/// Runs the `init` command: makes the wiki, installs its Obsidian config and
/// wires git's merge driver, and says where, as v1 does.
///
/// The arguments are checked in v1's order: an empty `--path`; the root,
/// from `--path` or the working folder; the name, from the argument or the
/// root's folder, refused where it is not UTF-8; and `--settings`, held to
/// what a settings file is held to. A root inside a wiki, sharing the user's
/// global config or holding a hook is refused. A root with its own index is
/// left as it is. The run says so, warns on stderr if `--settings` differs
/// from the wiki's settings and exits 0. Otherwise each notice prints,
/// then the root, the attributes files left as they stood, and the warnings
/// of a setup left unfinished, or, on a terminal, the one manual step, all
/// on stderr.
pub(crate) fn run(
    output: &mut Output,
    args: &InitArgs,
    config: &Config,
    context: Context<'_>,
) -> Result<CommandOutcome, CommandError> {
    app_root::refuse_empty_path(args.path.as_deref())?;
    let places = Places {
        cwd: config.cwd.as_deref(),
        home: config.user_home.as_deref(),
    };
    let given = args.name.as_deref().filter(|name| !name.is_empty());
    let (path, name) = match &args.path {
        Some(path) => {
            let path = root::resolve_wiki_root(Some(path), &[], &places, context)?;
            let name = given.unwrap_or_else(|| path.file_name().unwrap_or_default());
            let name = name.to_owned();
            (path, name)
        }
        None => {
            let cwd = config.cwd.as_ref().map_err(|error| {
                CommandError::ResolveRoot(ResolveRootError::Cwd {
                    text: codec::os_error_text(error),
                })
            })?;
            let name = given.unwrap_or_else(|| cwd.file_name().unwrap_or_default());
            (cwd.join(DEFAULT_WIKI_NAME), name.to_owned())
        }
    };
    let name = name
        .to_str()
        .ok_or(CommandError::NotUtf8 { option: "NAME" })?;
    let seed = parse_settings(args.settings.as_deref())?;
    // A default wiki folder can link into another wiki or repository.
    let resolved = root::resolve_wiki_root(Some(&path), &[], &places, context)?;
    root::refuse_nested_init(&resolved, &places)?;
    root::refuse_hook(&resolved)?;
    // An existing wiki is never swept again by init.
    if fs::symlink_metadata(resolved.join(INDEX)).is_ok_and(|metadata| metadata.is_file()) {
        output.status(&format!(
            "Wiki already initialized at: {}",
            path::diagnostic(&path)
        ))?;
        unapplied_settings(output, &resolved, seed.as_ref(), config)?;
        return Ok(CommandOutcome::Success);
    }
    // An attributes file the wiring would read and wait on, or cannot read,
    // or an ignore file its read of an attributes file's changes would, is
    // refused before anything is written.
    merge_driver::refuse_irregular_attributes(&config.git, &resolved, context)?;
    merge_driver::refuse_irregular_ignores(&config.git, &resolved, context)?;
    let wiring = merge_driver::read_wiring(&config.git, &resolved, context)?;
    let offline = offline_mode(config);
    let pinned = clock::pinned_now(config)?;
    // The symlinks the run writes through and what the install of the staged
    // config writes are checked before init writes anything, on one listing
    // of each repository's links, so a run they would refuse leaves the tree
    // as it was.
    let links = TrackedLinks::new(&config.git, context);
    let named = root::named_paths(args.path.as_deref(), &path, &places, config.pwd.as_deref())?;
    tracked::refuse_linked_wiki(&links, &named, &resolved, Writes::Cache)?;
    obsidian::check_vault(&resolved, offline, &links)?;
    let Run { result, notices } = init::init(
        &config.git,
        &resolved,
        InitOptions {
            name,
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
    let Run { result, notices } =
        obsidian::update_config(&config.git, &resolved, offline, &config.env, context);
    for notice in &notices {
        output.event(notice)?;
    }
    let warnings = result?;
    let wiring = merge_driver::write_wiring(&config.git, wiring.as_ref(), context);
    if let Ok(skipped) = &wiring {
        output.status(&format!("Initialized wiki at: {}", path::diagnostic(&path)))?;
        unapplied_settings(output, &resolved, seed.as_ref(), config)?;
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
        output.terminal_hint(OBSIDIAN_SETUP_HINT)?;
    }
    Ok(CommandOutcome::Success)
}

/// Returns the value of `OFFLINE_MODE` in the environment of `config`.
pub(crate) fn offline_mode(config: &Config) -> Option<&OsStr> {
    config
        .env
        .iter()
        .find(|(name, _)| name == obsidian::OFFLINE_MODE)
        .map(|(_, value)| value.as_os_str())
}

/// Returns the object `--settings` gives, as v1's `parse_settings` reads
/// it: held to what a settings file is held to, so a seed that reads is
/// never written as a file the next command refuses.
///
/// # Errors
///
/// Returns [`CommandError::InvalidSettings`] for text the strict reader
/// refuses, and [`CommandError::SettingsNotObject`] for a value that is no
/// object.
fn parse_settings(value: Option<&str>) -> Result<Option<Vec<(String, Value)>>, CommandError> {
    let Some(value) = value else {
        return Ok(None);
    };
    match json::strict_loads(value) {
        Ok(Value::Dict(members)) => Ok(Some(members)),
        Ok(_) => Err(CommandError::SettingsNotObject),
        Err(error) => Err(CommandError::InvalidSettings {
            reason: error.to_string(),
        }),
    }
}

/// Says on stderr where `settings`, the object `--settings` gives, is not
/// what the wiki at `root` holds, as v1's `_echo_unapplied_settings` does:
/// `init` never changes the settings of a wiki that stands, and exits 0
/// there, so the line is the one sign that the policy is not in force.
///
/// The two compare as JSON text with sorted keys, so neither the order of
/// the keys nor the spacing counts, and a file that is missing or does not
/// read holds something else.
fn unapplied_settings(
    output: &mut Output,
    root: &Path,
    settings: Option<&Vec<(String, Value)>>,
    config: &Config,
) -> Result<(), CommandError> {
    let Some(settings) = settings else {
        return Ok(());
    };
    let sorted = DumpOptions {
        sort_keys: true,
        ..DumpOptions::default()
    };
    let held = if root.join(SETTINGS).is_file() {
        let held = Settings::new(root.to_path_buf(), config.tzpath.clone());
        held.file()
            .ok()
            .map(|members| json::dumps(&Value::Dict(members.to_vec()), sorted))
    } else {
        None
    };
    if held != Some(json::dumps(&Value::Dict(settings.clone()), sorted)) {
        output.warning(&format!(
            "--settings was not applied: init leaves the settings of the wiki at {} as they \
            are.",
            path::diagnostic(root)
        ))?;
    }
    Ok(())
}
