//! Plans top-level vault settings in write order. A later merge reads the
//! text planned by an earlier one, so staged files and defaults compose
//! before any JSON file is replaced.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use include_dir::DirEntry;
use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::LoadError;
use wiki_pytext::json::Value;
use wiki_pytext::path;

use crate::asset;
use crate::filesystem::FileId;
use crate::obsidian;
use crate::obsidian::ConfigError;
use crate::obsidian::PLUGINS;
use crate::obsidian::STAGED;
use crate::obsidian::StagedConfig;
use crate::obsidian::VAULT;
use crate::obsidian::plugins::BUNDLED;
use crate::settings::WIKI_DIR;
use crate::tracked::TrackedLinks;

const ENABLED_PLUGINS: &str = "community-plugins.json";
const APP: &str = "app.json";

/// Absolute links make Obsidian's autocomplete write the form lint reads.
const APP_DEFAULTS: &[(&str, &str)] = &[("newLinkFormat", "absolute")];

/// Merges a staged JSON value into the vault's settings for `name`.
///
/// Top-level arrays append missing items in staged order, using Python's
/// membership rules. Objects merge recursively in the vault's key order.
/// Staged values replace existing ones, including nested arrays.
///
/// # Errors
///
/// Returns [`ConfigError::Merge`] unless both values are arrays or both
/// are objects.
pub fn merge_settings(
    target: &Value,
    source: &Value,
    name: impl AsRef<OsStr>,
) -> Result<Value, ConfigError> {
    match (target, source) {
        (Value::List(target), Value::List(source)) => {
            let mut merged = target.clone();
            for item in source {
                if !merged.iter().any(|kept| python_eq(kept, item)) {
                    merged.push(item.clone());
                }
            }
            Ok(Value::List(merged))
        }
        (Value::Dict(target), Value::Dict(source)) => {
            let mut merged = target.clone();
            merge_objects(&mut merged, source);
            Ok(Value::Dict(merged))
        }
        _ => Err(ConfigError::Merge {
            source_kind: kind(source),
            target_kind: kind(target),
            name: Path::new(VAULT).join(name.as_ref()),
        }),
    }
}

fn merge_objects(target: &mut Vec<(String, Value)>, source: &[(String, Value)]) {
    for (key, value) in source {
        let existing = target.iter_mut().find(|(held, _)| held == key);
        match (existing, value) {
            (Some((_, Value::Dict(held))), Value::Dict(members)) => merge_objects(held, members),
            (Some((_, held)), value) => *held = value.clone(),
            (None, value) => target.push((key.clone(), value.clone())),
        }
    }
}

/// Returns the files to write. Preflight supplies `links` to check every
/// input before reading it. Installation repeats the merges on current data.
pub(super) fn plan(
    root: &Path,
    staged: &StagedConfig<'_>,
    links: Option<&TrackedLinks<'_>>,
) -> Result<Vec<(PathBuf, String)>, ConfigError> {
    let vault = root.join(VAULT);
    let mut plan = VaultPlan {
        root,
        links,
        writes: Vec::new(),
    };
    for name in staged.json_names()? {
        let (text, source) = staged.read_json(root, &name, links)?;
        let target = destination(root, &vault, &name);
        // Check the path for every staged file, even a second spelling of
        // a setting we already plan to write.
        let exists = obsidian::input_metadata(root, &target, links)?.is_some();
        let planned = plan.text(&target);
        let text = if exists || planned.is_some() {
            let existing = read_vault(root, &target, planned)?;
            json_text(&merge_settings(&existing, &source, &name)?)
        } else {
            // A new file keeps its original formatting.
            text
        };
        plan.set(target, text);
    }
    plan.enable_bundled(&vault)?;
    plan.seed_defaults(&vault)?;
    Ok(plan.writes)
}

struct VaultPlan<'a> {
    root: &'a Path,
    links: Option<&'a TrackedLinks<'a>>,
    writes: Vec<(PathBuf, String)>,
}

impl VaultPlan<'_> {
    fn enable_bundled(&mut self, vault: &Path) -> Result<(), ConfigError> {
        let path = vault.join(ENABLED_PLUGINS);
        let existing = self.current(&path, Value::List(Vec::new()))?;
        let bundled = Value::List(
            BUNDLED
                .iter()
                .map(|&id| Value::Str(id.to_owned()))
                .collect(),
        );
        let merged = merge_settings(&existing, &bundled, ENABLED_PLUGINS)?;
        self.set(path, json_text(&merged));
        Ok(())
    }

    fn seed_defaults(&mut self, vault: &Path) -> Result<(), ConfigError> {
        let path = vault.join(APP);
        let existing = self.current(&path, Value::Dict(Vec::new()))?;
        let mut missing = Vec::new();
        for &(key, value) in APP_DEFAULTS {
            if let Value::Dict(members) = &existing
                && members.iter().any(|(held, _)| held == key)
            {
                continue;
            }
            missing.push((key.to_owned(), Value::Str(value.to_owned())));
        }
        if !missing.is_empty() {
            let merged = merge_settings(&existing, &Value::Dict(missing), APP)?;
            self.set(path, json_text(&merged));
        }
        Ok(())
    }

    fn current(&self, path: &Path, default: Value) -> Result<Value, ConfigError> {
        let planned = self.text(path);
        if planned.is_none() && obsidian::input_metadata(self.root, path, self.links)?.is_none() {
            return Ok(default);
        }
        read_vault(self.root, path, planned)
    }

    fn text(&self, path: &Path) -> Option<&str> {
        self.writes
            .iter()
            .find(|(entry, _)| entry == path)
            .map(|(_, text)| text.as_str())
    }

    /// A second change to the same file keeps its original write position.
    fn set(&mut self, path: PathBuf, text: String) {
        match self.writes.iter_mut().find(|(entry, _)| *entry == path) {
            Some((_, planned)) => *planned = text,
            None => self.writes.push((path, text)),
        }
    }
}

impl StagedConfig<'_> {
    fn json_names(&self) -> Result<Vec<OsString>, ConfigError> {
        let mut names = match self {
            Self::Folder(folder) => obsidian::sorted_names(folder)?,
            Self::Template => {
                let mut names: Vec<_> = obsidian::visible(&asset::OBSIDIAN)
                    .filter_map(|(name, entry)| match entry {
                        DirEntry::File(_) => Some(name.to_owned()),
                        DirEntry::Dir(_) => None,
                    })
                    .collect();
                names.sort();
                names
            }
        };
        names.retain(|name| name.as_bytes().ends_with(b".json"));
        Ok(names)
    }

    /// Validates the source even when an empty vault needs no merge.
    fn read_json(
        &self,
        root: &Path,
        name: &OsStr,
        links: Option<&TrackedLinks<'_>>,
    ) -> Result<(String, Value), ConfigError> {
        let bytes = match self {
            Self::Folder(folder) => {
                let path = folder.join(name);
                if let Some(links) = links {
                    obsidian::check_link(root, &path, links)?;
                }
                obsidian::read_regular(root, &path)?
            }
            Self::Template => asset::OBSIDIAN
                .get_file(Path::new(name))
                .expect("a listed template file should exist")
                .contents()
                .to_vec(),
        };
        let name = Path::new(STAGED).join(name);
        let text = decode(bytes, &name)?;
        let source = json::strict_loads(&text).map_err(|error| {
            // Preserve Python's distinct digit-limit error for staged integers.
            if error == json::StrictLoadError::TooLarge
                && let Err(error @ LoadError::Digits(_)) = json::loads(&text)
            {
                return ConfigError::StagedJson(error);
            }
            ConfigError::MalformedJson {
                name,
                reason: error.to_string(),
            }
        })?;
        Ok((text, source))
    }
}

fn read_vault(root: &Path, path: &Path, planned: Option<&str>) -> Result<Value, ConfigError> {
    let name = obsidian::below(root, path);
    let text = match planned {
        Some(text) => Cow::Borrowed(text),
        None => Cow::Owned(decode(obsidian::read_regular(root, path)?, &name)?),
    };
    json::strict_loads(&text).map_err(|error| ConfigError::MalformedJson {
        name,
        reason: error.to_string(),
    })
}

fn decode(bytes: Vec<u8>, name: &Path) -> Result<String, ConfigError> {
    codec::read_text_owned(bytes).map_err(|error| ConfigError::MalformedJson {
        name: name.to_path_buf(),
        reason: format!("not valid UTF-8 at byte {}", error.start()),
    })
}

/// Merged vault files use two-space indentation and a final newline.
fn json_text(value: &Value) -> String {
    let mut text = json::dumps(
        value,
        DumpOptions {
            indent: Some(2),
            ..DumpOptions::default()
        },
    );
    text.push('\n');
    text
}

/// Staged settings and their defaults must use the same planned path when
/// the destination volume folds case, even on the first install.
fn destination(root: &Path, vault: &Path, name: &OsStr) -> PathBuf {
    for managed in [ENABLED_PLUGINS, APP] {
        if name != managed
            && name.as_bytes().eq_ignore_ascii_case(managed.as_bytes())
            && vault_folds_case(root, vault)
        {
            return vault.join(managed);
        }
    }
    vault.join(name)
}

/// Checks a real entry on the destination volume without writing a probe.
/// Before installation a linked vault may still be empty. Use its resolved
/// name in that case, or the wiki marker when the vault does not yet exist.
fn vault_folds_case(root: &Path, vault: &Path) -> bool {
    let resolved = path::realpath(vault, root).unwrap_or_else(|_| vault.to_owned());
    for entry in [vault.join(PLUGINS), resolved, root.join(WIKI_DIR)] {
        let Some(name) = entry.file_name() else {
            continue;
        };
        let Ok(original) = fs::symlink_metadata(&entry) else {
            continue;
        };
        let mut alias = name.to_ascii_uppercase();
        if alias == name {
            alias.make_ascii_lowercase();
        }
        if alias != name {
            return fs::symlink_metadata(entry.with_file_name(alias))
                .is_ok_and(|other| FileId::of(&other) == FileId::of(&original));
        }
    }
    false
}

/// Python checks container membership by identity before equality. Its JSON
/// reader reuses one NaN object, so even nested NaNs compare equal here.
fn python_eq(first: &Value, second: &Value) -> bool {
    match (first, second) {
        (Value::Null, Value::Null) => true,
        (Value::Str(first), Value::Str(second)) => first == second,
        (Value::Float(first), Value::Float(second)) => {
            first == second || (first.is_nan() && second.is_nan())
        }
        (Value::List(first), Value::List(second)) => {
            (first.len() == second.len())
                && first
                    .iter()
                    .zip(second)
                    .all(|(first, second)| python_eq(first, second))
        }
        (Value::Dict(first), Value::Dict(second)) => {
            (first.len() == second.len())
                && first.iter().all(|(key, value)| {
                    second
                        .iter()
                        .any(|(other, held)| (other == key) && python_eq(value, held))
                })
        }
        _ => matches!((integer(first), integer(second)), (Some(a), Some(b)) if a == b),
    }
}

/// Python compares booleans and integral floats as integers. Comparing
/// decimal text avoids rounding a large integer to the nearest float.
fn integer(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::Bool(true) => Some(Cow::Borrowed("1")),
        Value::Bool(false) => Some(Cow::Borrowed("0")),
        Value::Int(int) => Some(Cow::Borrowed(int.as_str())),
        Value::Float(value) if *value == 0.0 => Some(Cow::Borrowed("0")),
        Value::Float(value) if value.is_finite() && value.fract() == 0.0 => {
            Some(Cow::Owned(format!("{value:.0}")))
        }
        _ => None,
    }
}

/// Returns the name Python gives the type of `value`.
fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "str",
        Value::List(_) => "list",
        Value::Dict(_) => "dict",
    }
}
