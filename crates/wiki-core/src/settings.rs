//! Per-wiki policy from `.wiki/settings.json`.
//!
//! [`Settings`] reads the file once and checks each block on first use.
//! Commands that need the whole policy call [`Settings::validate`] so the
//! first error follows the documented block order. Warnings follow file
//! order. Writers reread the file to check the plan against current policy.

use std::fmt;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::path;
use wiki_pytext::re::CompileError;
use wiki_pytext::repr;

use crate::lint::Issue;
use crate::lint::IssueKind;
use crate::notice::Notice;
use crate::read;
use crate::read::ReadError;

pub(crate) mod naming;
mod paths;
mod timestamp;

pub use crate::settings::naming::NamingPolicy;
pub use crate::settings::naming::Predicate;
pub use crate::settings::naming::ValidateNameError;
pub use crate::settings::naming::Violation;
pub use crate::settings::paths::ExcludePolicy;
pub use crate::settings::paths::ExcludeReason;
pub use crate::settings::paths::LinkFolder;
pub use crate::settings::paths::LinkReason;
pub use crate::settings::timestamp::TIMESTAMP_DIRECTIVE;
pub use crate::settings::timestamp::TIMESTAMP_TOKEN;
pub use crate::settings::timestamp::TimestampPolicy;

/// The control folder that declares a wiki's root.
pub(crate) const WIKI_DIR: &str = ".wiki";

/// The settings file below a wiki's root.
pub const SETTINGS: &str = ".wiki/settings.json";

/// Characters that would break the index, link, category or heading grammar
/// inside a path component. Slash separates components in a link target.
pub(crate) const LINK_DELIMITERS: [char; 6] = ['*', '\\', '[', ']', '|', '#'];

/// One conventional terminal line of JSON before the truncation marker.
const VALUE_CHARS: usize = 80;

/// JSON object members in file order.
type Members = Vec<(String, Value)>;

type Cached<T> = OnceLock<Result<T, CheckSettingsError>>;

/// A snapshot of a wiki's settings, including any errors encountered on first use.
#[derive(Debug)]
pub struct Settings {
    root: PathBuf,
    tzpath: Vec<PathBuf>,
    file: Cached<Option<Members>>,
    naming: Cached<NamingPolicy>,
    timestamp: Cached<TimestampPolicy>,
    map: Cached<MapPolicy>,
    titles: Cached<bool>,
    lint: Cached<bool>,
    exclude: Cached<ExcludePolicy>,
    links: Cached<Vec<LinkFolder>>,
}

impl Settings {
    /// Creates a lazy reader for the resolved wiki `root`.
    ///
    /// Named time zones are looked up in the directories in `tzpath`.
    pub fn new(root: PathBuf, tzpath: Vec<PathBuf>) -> Self {
        Self {
            root,
            tzpath,
            file: OnceLock::new(),
            naming: OnceLock::new(),
            timestamp: OnceLock::new(),
            map: OnceLock::new(),
            titles: OnceLock::new(),
            lint: OnceLock::new(),
            exclude: OnceLock::new(),
            links: OnceLock::new(),
        }
    }

    /// Uses `seed` as the file contents so `init` can check a policy before writing it.
    pub fn seeded(root: PathBuf, tzpath: Vec<PathBuf>, seed: Vec<(String, Value)>) -> Self {
        Self {
            file: OnceLock::from(Ok(Some(seed))),
            ..Self::new(root, tzpath)
        }
    }

    /// Returns the resolved wiki root to which these settings apply.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Checks all blocks in the order listed in `docs/configuration.rst`.
    ///
    /// Only `init` and `lint` follow symlinks to check external link folders.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the first invalid block.
    pub fn validate(&self) -> Result<(), CheckSettingsError> {
        self.naming()?;
        self.timestamp()?;
        self.map()?;
        self.titles_required()?;
        self.lint_strict()?;
        self.exclude()?;
        self.links()?;
        Ok(())
    }

    /// Returns the original keys and values in file order, or an empty slice
    /// for a missing file.
    ///
    /// # Errors
    ///
    /// Returns [`CheckSettingsError::Unreadable`] for a read failure, a
    /// non-regular file or a byte-order mark, [`CheckSettingsError::Malformed`]
    /// for invalid UTF-8 or JSON, and [`CheckSettingsError::NotAnObject`]
    /// for any top-level value other than an object.
    pub fn file(&self) -> Result<&[(String, Value)], CheckSettingsError> {
        Ok(self.snapshot()?.unwrap_or_default())
    }

    /// Writers must distinguish a missing marker from a file containing `{}`.
    fn snapshot(&self) -> Result<Option<&[(String, Value)]>, CheckSettingsError> {
        Ok(cached(&self.file, || read(&self.root))?.as_deref())
    }

    /// Checks the current file against the plan. Only a marker missing on
    /// the first read may be restored.
    pub(crate) fn needs_restore(&self) -> Result<bool, CheckSettingsError> {
        let planned = self.snapshot()?;
        let Some(current) = read(&self.root)? else {
            return match planned {
                None => Ok(true),
                Some(_) => Err(CheckSettingsError::Changed),
            };
        };
        let planned = planned.unwrap_or_default();
        if current == planned || canonical_policy(current) == canonical_policy(planned.to_vec()) {
            return Ok(false);
        }
        Err(CheckSettingsError::Changed)
    }

    /// Requires a present marker with the policy used to make the plan.
    pub(crate) fn refuse_changed(&self) -> Result<(), CheckSettingsError> {
        if self.needs_restore()? {
            return Err(CheckSettingsError::Changed);
        }
        Ok(())
    }

    /// Returns the rules for page and folder names.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the naming block.
    pub fn naming(&self) -> Result<&NamingPolicy, CheckSettingsError> {
        self.policy(Block::Naming, &self.naming, NamingPolicy::parse)
    }

    /// Returns the format and time zone for frontmatter stamps.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the timestamp block.
    pub fn timestamp(&self) -> Result<&TimestampPolicy, CheckSettingsError> {
        self.policy(Block::Timestamp, &self.timestamp, |block| {
            TimestampPolicy::parse(block, &self.tzpath)
        })
    }

    /// Returns the tree rendering options.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the map block.
    pub fn map(&self) -> Result<&MapPolicy, CheckSettingsError> {
        self.policy(Block::Map, &self.map, MapPolicy::parse)
    }

    /// Returns whether every index and page needs an authored title.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the titles block.
    pub fn titles_required(&self) -> Result<bool, CheckSettingsError> {
        self.policy(Block::Titles, &self.titles, |block| {
            get(block, "required").map_or(Ok(false), |value| flag(value, "titles.required"))
        })
        .copied()
    }

    /// Returns whether stale links fail lint.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the lint block.
    pub fn lint_strict(&self) -> Result<bool, CheckSettingsError> {
        self.policy(Block::Lint, &self.lint, |block| {
            get(block, "strict").map_or(Ok(false), |value| flag(value, "lint.strict"))
        })
        .copied()
    }

    /// Returns the indexing exclusions.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the exclude block.
    pub fn exclude(&self) -> Result<&ExcludePolicy, CheckSettingsError> {
        self.policy(Block::Exclude, &self.exclude, ExcludePolicy::parse)
    }

    /// Returns the first spelling of each permitted external folder in file order.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or the links block.
    pub fn links(&self) -> Result<&[LinkFolder], CheckSettingsError> {
        self.policy(Block::Links, &self.links, |block| {
            paths::links(block, &self.root)
        })
        .map(Vec::as_slice)
    }

    /// A missing block uses its defaults. An explicit `null` is a type error.
    fn policy<'a, T>(
        &self,
        block: Block,
        cache: &'a Cached<T>,
        parse: impl FnOnce(&[(String, Value)]) -> Result<T, CheckSettingsError>,
    ) -> Result<&'a T, CheckSettingsError> {
        cached(cache, || match get(self.file()?, block.name()) {
            None => parse(&[]),
            Some(Value::Dict(members)) => parse(members),
            Some(_) => Err(CheckSettingsError::Block(block)),
        })
    }

    /// Returns the first rule `name` breaks, or `None` for a valid name.
    ///
    /// # Errors
    ///
    /// Returns [`ValidateNameError::Settings`] for invalid settings and
    /// [`ValidateNameError::Search`] if matching `naming.pattern` exhausts
    /// the backtracking stack.
    pub fn name_violation(&self, name: &str) -> Result<Option<Violation>, ValidateNameError> {
        self.naming()?.violation(name)
    }

    /// Returns whether `name` follows the naming policy.
    ///
    /// # Errors
    ///
    /// Returns the [`ValidateNameError`] from [`Self::name_violation`].
    pub fn validate_name(&self, name: &str) -> Result<bool, ValidateNameError> {
        Ok(self.name_violation(name)?.is_none())
    }

    /// Returns notices for unknown keys, patterns with leading or trailing
    /// spaces, and ineffective `naming.leading_digits` settings in file order.
    ///
    /// Callers validate the file first and emit these warnings once, before
    /// the command's other notices.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] for the file or, when checking
    /// `leading_digits`, the naming block.
    pub fn warnings(&self) -> Result<Vec<Notice>, CheckSettingsError> {
        Ok(self
            .ineffective()?
            .into_iter()
            .map(Warning::notice)
            .collect())
    }

    /// Reports unknown keys as lint issues and all other warnings as notices.
    ///
    /// # Errors
    ///
    /// Returns the same [`CheckSettingsError`] as [`Self::warnings`].
    pub fn lint_warnings(&self) -> Result<(Vec<Issue>, Vec<Notice>), CheckSettingsError> {
        let mut issues = Vec::new();
        let mut notices = Vec::new();
        for warning in self.ineffective()? {
            match warning {
                Warning::Unknown(key) => {
                    let line = format!("{SETTINGS}: {}", unknown_key_reason(&key));
                    issues.push(
                        Issue::new(IssueKind::UnknownSettingsKey, SETTINGS, line).with("key", key),
                    );
                }
                _ => notices.push(warning.notice()),
            }
        }
        Ok((issues, notices))
    }

    /// Scans the original object so unknown keys and repeated patterns keep
    /// their positions relative to other warnings.
    fn ineffective(&self) -> Result<Vec<Warning<'_>>, CheckSettingsError> {
        let mut warnings = Vec::new();
        for (key, value) in self.file()? {
            let Some(block) = Block::named(key) else {
                warnings.push(Warning::Unknown(key.clone()));
                continue;
            };
            let Value::Dict(entries) = value else {
                continue;
            };
            for (leaf, value) in entries {
                match (block, leaf.as_str(), value) {
                    (Block::Exclude, "patterns", Value::List(patterns)) => {
                        for pattern in patterns {
                            if let Value::Str(pattern) = pattern
                                && (pattern.starts_with(' ') || pattern.ends_with(' '))
                            {
                                warnings.push(Warning::PaddedPattern(pattern));
                            }
                        }
                    }
                    (Block::Naming, "leading_digits", Value::Bool(false))
                        if !self.naming()?.validate.contains(&Predicate::Identifier) =>
                    {
                        warnings.push(Warning::UnusedLeadingDigits);
                    }
                    _ if !block.has_key(leaf) => {
                        warnings.push(Warning::Unknown(format!("{key}.{leaf}")));
                    }
                    _ => {}
                }
            }
        }
        Ok(warnings)
    }
}

enum Warning<'a> {
    Unknown(String),
    PaddedPattern(&'a str),
    UnusedLeadingDigits,
}

impl Warning<'_> {
    fn notice(self) -> Notice {
        let (key, reason) = match self {
            Self::Unknown(key) => {
                let reason = unknown_key_reason(&key);
                (key, reason)
            }
            Self::PaddedPattern(pattern) => {
                let key = "exclude.patterns";
                let reason = format!(
                    "{key} entry {} starts or ends with a space (the space is part of the pattern)",
                    repr::py_repr(pattern)
                );
                (key.to_owned(), reason)
            }
            Self::UnusedLeadingDigits => {
                let key = "naming.leading_digits";
                let reason = format!(
                    "{key} is false without 'identifier' in naming.validate (it has no effect)"
                );
                (key.to_owned(), reason)
            }
        };
        Notice::SettingsWarning {
            path: SETTINGS.to_owned(),
            key,
            reason,
        }
    }
}

fn unknown_key_reason(key: &str) -> String {
    format!("unknown key {} (ignored)", repr::py_repr(key))
}

/// A recognized settings block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// `naming`, the rules a page or folder name follows.
    Naming,
    /// `timestamp`, the zone and the format of a stamp.
    Timestamp,
    /// `map`, how to render the directory tree.
    Map,
    /// `titles`, whether every file needs a title.
    Titles,
    /// `lint`, whether a stale link fails `lint`.
    Lint,
    /// `exclude`, patterns to skip when indexing.
    Exclude,
    /// `links`, the folders outside the wiki a link may reach.
    Links,
}

impl Block {
    /// All blocks in the order checked by [`Settings::validate`].
    pub const ALL: [Self; 7] = [
        Self::Naming,
        Self::Timestamp,
        Self::Map,
        Self::Titles,
        Self::Lint,
        Self::Exclude,
        Self::Links,
    ];

    /// Returns the block's key in the file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Naming => "naming",
            Self::Timestamp => "timestamp",
            Self::Map => "map",
            Self::Titles => "titles",
            Self::Lint => "lint",
            Self::Exclude => "exclude",
            Self::Links => "links",
        }
    }

    fn has_key(self, key: &str) -> bool {
        match self {
            Self::Naming => naming::default_for(key).is_some(),
            Self::Timestamp => matches!(key, "timezone" | "format"),
            Self::Map => matches!(key, "desc_limit" | "indent" | "ellipsis"),
            Self::Titles => key == "required",
            Self::Lint => key == "strict",
            Self::Exclude => key == "patterns",
            Self::Links => key == "external",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|block| block.name() == name)
    }
}

impl fmt::Display for Block {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// Presentation defaults for `wiki map`.
#[derive(Debug)]
pub struct MapPolicy {
    /// Maximum description length in characters. Both `null` and `-1` mean unlimited.
    pub desc_limit: Option<Int>,
    /// Indent for each level.
    pub indent: String,
    /// Suffix for a truncated description.
    pub ellipsis: String,
}

impl MapPolicy {
    fn parse(block: &[(String, Value)]) -> Result<Self, CheckSettingsError> {
        let desc_limit = match get(block, "desc_limit") {
            None | Some(Value::Null) => None,
            Some(Value::Int(int)) if *int == Int::from(-1_i64) => None,
            Some(Value::Int(int)) if *int > Int::from(-1_i64) => Some(int.clone()),
            Some(value) => return Err(wrong("map.desc_limit", "be an int >= -1 or null", value)),
        };
        let indent = get(block, "indent").map_or(Ok("  "), |value| string(value, "map.indent"))?;
        let ellipsis =
            get(block, "ellipsis").map_or(Ok("..."), |value| string(value, "map.ellipsis"))?;
        Ok(Self {
            desc_limit,
            indent: indent.to_owned(),
            ellipsis: ellipsis.to_owned(),
        })
    }
}

/// A settings file or policy error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CheckSettingsError {
    /// The file changed after the run read its policy.
    #[error("{SETTINGS} changed during the run. Check or restore it before rerunning.")]
    Changed,
    /// The file cannot be read or starts with a byte-order mark.
    #[error("Cannot read {SETTINGS} ({0}).")]
    Unreadable(String),
    /// The file is not UTF-8 or fails strict JSON parsing.
    #[error("Malformed JSON in {SETTINGS}: {0}")]
    Malformed(String),
    /// The top-level value must be an object.
    #[error("{SETTINGS} must be a JSON object.")]
    NotAnObject,
    /// A recognized block must be an object.
    #[error("The {0} block must be a JSON object in {SETTINGS}.")]
    Block(Block),
    /// A key holds a value of the wrong kind or range.
    #[error("{key} must {rule}, got {value} in {SETTINGS}.")]
    Value {
        /// The key, or the key's entry.
        key: &'static str,
        /// What the value must be or do.
        rule: &'static str,
        /// The value as abbreviated JSON.
        value: String,
    },
    /// A predicate listed in `naming.validate` is unknown.
    #[error(
        "Unknown naming predicate {} (must be one of {}) in {SETTINGS}.",
        repr::py_repr(.0), Predicate::ALL.map(Predicate::name).join(", ")
    )]
    Predicate(String),
    /// `naming.min_length` is above `naming.max_length`.
    #[error(
        "naming.min_length ({min_length}) must not exceed naming.max_length ({max_length}) in {SETTINGS}."
    )]
    Lengths {
        /// The least length.
        min_length: Int,
        /// The greatest length.
        max_length: Int,
    },
    /// `naming.pattern` is invalid under Python's regex syntax.
    #[error("naming.pattern in {SETTINGS} is not a valid regex: {}", path::diagnostic(.0))]
    InvalidPattern(String),
    /// An integer in `naming.pattern` exceeds Python's digit limit. Python
    /// reports this separately from a regex syntax error.
    #[error("{0}")]
    PatternDigits(String),
    /// Python accepts `naming.pattern`, but the regex engine cannot run it.
    #[error("naming.pattern of {SETTINGS} is a regex this engine does not run")]
    UnsupportedPattern(#[source] Arc<CompileError>),
    /// An unsupported directive in `timestamp.format`.
    #[error(
        "Unsupported timestamp.format directive {} (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got {format} in {SETTINGS}.",
        repr::py_repr(.directive)
    )]
    Directive {
        /// The `%` and the following character, if any.
        directive: String,
        /// The format as abbreviated JSON.
        format: String,
    },
    /// A digit, or a directive that writes one, follows `%z` or `%:z`.
    #[error(
        "timestamp.format must not follow {offset} with a digit ({} does), got {format} in {SETTINGS}.",
        repr::py_repr(.pair)
    )]
    OffsetDigit {
        /// The directive that writes the offset.
        offset: String,
        /// The directive and what follows it.
        pair: String,
        /// The format as abbreviated JSON.
        format: String,
    },
    /// A stamp in `timestamp.format` does not read back as itself.
    #[error(
        "timestamp.format must read back the stamp it writes ({} does not), got {format} in {SETTINGS}.",
        repr::py_repr(.stamp)
    )]
    ReadBack {
        /// The stamp.
        stamp: String,
        /// The format as abbreviated JSON.
        format: String,
    },
    /// The zone key is invalid or absent from the search path.
    #[error("Unknown timestamp.timezone {} in {SETTINGS}.", repr::py_repr(.key))]
    UnknownZone {
        /// The key.
        key: String,
        /// A well-formed key with no file on the zone search path. Python
        /// may still find this zone in its optional `tzdata` package.
        missing: bool,
    },
    /// The zone file of `timestamp.timezone` cannot write stamps.
    #[error(
        "timestamp.timezone {} names a zone file that cannot be used ({reason}) in {SETTINGS}.",
        repr::py_repr(.key)
    )]
    UnusableZone {
        /// The key.
        key: String,
        /// The reason the zone cannot be used.
        reason: String,
    },
    /// An invalid exclusion glob.
    #[error("Invalid exclude.patterns pattern {}: {reason} in {SETTINGS}.", repr::py_repr(.pattern))]
    ExcludePattern {
        /// The pattern.
        pattern: String,
        /// The violated rule.
        reason: ExcludeReason,
    },
    /// An invalid external folder or one that leads back into the wiki.
    #[error("Invalid links.external folder {}: {reason} in {SETTINGS}.", repr::py_repr(.folder))]
    LinkFolder {
        /// The folder, as written.
        folder: String,
        /// The violated rule.
        reason: LinkReason,
    },
}

impl CheckSettingsError {
    pub(crate) fn unreadable(error: &io::Error) -> Self {
        let reason = error
            .raw_os_error()
            .map_or_else(|| error.to_string(), codec::strerror);
        Self::Unreadable(reason)
    }
}

/// Caches failures too, so every reader sees the same policy or the same error.
fn cached<T>(
    cache: &Cached<T>,
    check: impl FnOnce() -> Result<T, CheckSettingsError>,
) -> Result<&T, CheckSettingsError> {
    cache.get_or_init(check).as_ref().map_err(Clone::clone)
}

/// A concurrent restore writes `{}` while `init` writes explicit naming
/// defaults. These agree, as do objects differing only in key order.
fn canonical_policy(mut members: Members) -> String {
    if get(&members, Block::Naming.name()).is_none() {
        members.extend(naming::naming_defaults());
    }
    let sorted = DumpOptions {
        sort_keys: true,
        ..DumpOptions::default()
    };
    json::dumps(&Value::Dict(members), sorted)
}

/// Reads the marker afresh, returning `None` only for a missing file.
fn read(root: &Path) -> Result<Option<Members>, CheckSettingsError> {
    // Only a missing file selects the defaults. Treating an unreadable
    // marker as absent could expose excluded paths to an update.
    let bytes = match read::read_regular(root, Path::new(SETTINGS)) {
        Ok(bytes) => bytes,
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(ReadError::Os { error, .. })
            if !matches!(error.raw_os_error(), Some(libc::ENXIO | libc::EOPNOTSUPP)) =>
        {
            return Err(CheckSettingsError::unreadable(&error));
        }
        Err(_) => {
            return Err(CheckSettingsError::Unreadable(
                "not a regular file".to_owned(),
            ));
        }
    };
    let text = codec::read_text(&bytes).map_err(|error| {
        CheckSettingsError::Malformed(format!("not valid UTF-8 at byte {}", error.start()))
    })?;
    if text.starts_with('\u{feff}') {
        return Err(CheckSettingsError::Unreadable(
            "it starts with a byte-order mark; remove the mark".to_owned(),
        ));
    }
    match json::strict_loads(&text) {
        Ok(Value::Dict(members)) => Ok(Some(members)),
        Ok(_) => Err(CheckSettingsError::NotAnObject),
        Err(error) => Err(CheckSettingsError::Malformed(error.to_string())),
    }
}

fn get<'a>(members: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    members
        .iter()
        .find_map(|(name, value)| (name == key).then_some(value))
}

fn flag(value: &Value, key: &'static str) -> Result<bool, CheckSettingsError> {
    match value {
        Value::Bool(flag) => Ok(*flag),
        _ => Err(wrong(key, "be a boolean", value)),
    }
}

/// Each caller checks entries in order so an earlier invalid string takes
/// precedence over a later type error.
fn list<'a>(
    value: &'a Value,
    key: &'static str,
    rule: &'static str,
) -> Result<&'a [Value], CheckSettingsError> {
    match value {
        Value::List(entries) => Ok(entries),
        _ => Err(wrong(key, rule, value)),
    }
}

fn string<'a>(value: &'a Value, key: &'static str) -> Result<&'a str, CheckSettingsError> {
    match value {
        Value::Str(text) => Ok(text),
        _ => Err(wrong(key, "be a string", value)),
    }
}

fn wrong(key: &'static str, rule: &'static str, value: &Value) -> CheckSettingsError {
    CheckSettingsError::Value {
        key,
        rule,
        value: as_json(value),
    }
}

fn quoted(text: &str) -> String {
    as_json(&Value::Str(text.to_owned()))
}

fn as_json(value: &Value) -> String {
    let mut text = json::dumps(value, DumpOptions::default());
    // The default JSON encoding escapes non-ASCII characters, so each byte
    // is a whole character.
    if text.len() > VALUE_CHARS {
        text.truncate(VALUE_CHARS);
        text.push_str("...");
    }
    text
}
