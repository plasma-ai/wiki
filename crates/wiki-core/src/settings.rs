//! A wiki's settings, `.wiki/settings.json`, read as v1 reads them: the file
//! once for policy, and each block when a command first reads it, as v1's
//! `_settings` and its cached policies do.
//! A writer checks the file again before applying the plan.
//!
//! v1 checks a block when it first reads it, and that is observable: which
//! of two malformed blocks a command names depends on which it reads first.
//! So each block is a cell of its own, checked when it is first read and
//! never again, and [`Settings::validate`] reads every cell in the order
//! `docs/configuration.rst` lists them, as v1's `_validate_settings` does for
//! the commands that read policy. Each error is v1's message, byte for byte,
//! but where the engine refuses input v1 runs, a user's regex or a format
//! past what the regex gateway runs.

use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::OnceLock;

use wiki_pytext::codec;
use wiki_pytext::json;
use wiki_pytext::json::DumpOptions;
use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::path;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::SearchError;
use wiki_pytext::repr;
use wiki_pytext::text;
use wiki_pytext::time::DateTime;
use wiki_pytext::time::Format;
use wiki_pytext::time::StrptimeError;
use wiki_pytext::time::TzInfo;
use wiki_pytext::time::ZoneInfoError;

use crate::exclusion::Exclusions;
use crate::lint::Issue;
use crate::lint::IssueKind;
use crate::notice::Notice;
use crate::read;
use crate::read::ReadError;

/// The control folder that declares a wiki's root.
pub(crate) const WIKI_DIR: &str = ".wiki";

/// The settings file, below a wiki's root.
pub const SETTINGS: &str = ".wiki/settings.json";

/// The settings file's keys and values in file order.
type Members = Vec<(String, Value)>;

/// What the check of a `timestamp.format` finds each `%` with: `%:z`, the
/// `%` and the character after it, or the `%` alone where it ends the
/// format.
pub static TIMESTAMP_DIRECTIVE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        "%(?::z|.?)",
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
    .expect("the gateway should compile the timestamp directive")
});

/// What the check of a `timestamp.format` cuts the format into: each
/// directive, and each character of the literal text.
pub static TIMESTAMP_TOKEN: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(
        "%:z|%.|[^%]",
        Flags {
            dot_all: true,
            ..Flags::default()
        },
    )
    .expect("the gateway should compile the timestamp token")
});

/// The `timestamp.format` directives: each writes a number of fixed width,
/// the offset or a percent sign, alike on every platform.
const STAMP_DIRECTIVES: [&str; 9] = ["%Y", "%m", "%d", "%H", "%M", "%S", "%z", "%:z", "%%"];

/// The directives that write the offset.
const STAMP_OFFSETS: [&str; 2] = ["%z", "%:z"];

/// What opens on a digit, which no offset may be followed by: a reader takes
/// two digits straight after an offset as its seconds wherever the rest
/// still reads.
const STAMP_DIGITS: [&str; 16] = [
    "%Y", "%m", "%d", "%H", "%M", "%S", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
];

/// The most characters a `timestamp.format` holds, as `rule` of the error
/// that refuses a longer one words it.
const STAMP_FORMAT_MAX: usize = 1_024;

/// The instants an authored `timestamp.format` must read back, in seconds
/// since the epoch: 2023-11-25T22:14:56Z and 2023-12-13T10:12:34Z. A misread
/// regroups digits, which `%m` and `%d` allow only on nonzero ones, so the
/// month, day, minute and second hold two nonzero digits in every zone, and
/// the hours sit twelve apart, so one of the two opens on a nonzero digit.
const STAMP_PROBES: [i64; 2] = [1_700_950_496, 1_702_462_354];

/// The format of a stamp in UTC, whose literal `Z` states the zone.
const UTC_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

/// The format of a stamp in a named zone, which writes its offset as
/// RFC 3339 does, `+01:00`.
const ZONED_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%:z";

/// How much of a wrong value an error prints before it cuts the value: one
/// terminal's width, so the value alone never wraps the error.
const VALUE_CHARS: usize = 80;

/// The characters a name never holds, whatever the naming block says: the
/// path separator, the index delimiter's, an escape and the other path
/// separator, the link and category grammar's, and a heading's.
const ALWAYS_DENIED: [char; 7] = ['/', '*', '\\', '[', ']', '|', '#'];

/// The name a page never takes, whatever the naming block says: the stem of
/// every folder's index.
const ALWAYS_RESERVED: &str = "_index";

/// A block of the settings file, in the order `validate` reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// `naming`, the rules a page or folder name follows.
    Naming,
    /// `timestamp`, the zone and the format of a stamp.
    Timestamp,
    /// `map`, how `map` writes a desc.
    Map,
    /// `titles`, whether every file needs a title.
    Titles,
    /// `lint`, whether a stale link fails `lint`.
    Lint,
    /// `exclude`, the patterns of what the wiki does not manage.
    Exclude,
    /// `links`, the folders outside the wiki a link may reach.
    Links,
}

impl Block {
    /// Every block, in the order `validate` reads them.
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

    /// Returns the keys the engine reads inside the block, v1's
    /// `settings_keys`.
    fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Naming => &[
                "validate",
                "allow",
                "deny",
                "pattern",
                "min_length",
                "max_length",
                "leading_digits",
                "reserved",
            ],
            Self::Timestamp => &["timezone", "format"],
            Self::Map => &["desc_limit", "indent", "ellipsis"],
            Self::Titles => &["required"],
            Self::Lint => &["strict"],
            Self::Exclude => &["patterns"],
            Self::Links => &["external"],
        }
    }

    /// Returns the block whose key is `name`, if one is.
    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|block| block.name() == name)
    }
}

impl fmt::Display for Block {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// A rule of `naming.validate`: a test of Python's `str` that a name, less
/// the characters `naming.allow` lists, must pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Predicate {
    /// `ascii`, `str.isascii`.
    Ascii,
    /// `alpha`, `str.isalpha`.
    Alpha,
    /// `alphanum`, `str.isalnum`.
    Alphanum,
    /// `identifier`, `str.isidentifier`.
    Identifier,
}

impl Predicate {
    /// Every rule, in the order v1's error lists them.
    const ALL: [Self; 4] = [Self::Ascii, Self::Alpha, Self::Alphanum, Self::Identifier];

    /// Returns the rule's name in the file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::Alpha => "alpha",
            Self::Alphanum => "alphanum",
            Self::Identifier => "identifier",
        }
    }
}

/// The effective naming policy, v1's `_naming_policy`: the naming block over
/// its defaults, with the characters and the name that are always refused.
#[derive(Debug)]
pub struct NamingPolicy {
    /// The rules a name less the allowed characters passes, in the order
    /// the block lists them.
    pub validate: Vec<Predicate>,
    /// The characters the rules do not test.
    pub allow: BTreeSet<char>,
    /// The characters no name holds: the block's and the structural ones.
    pub deny: BTreeSet<char>,
    /// The regex a whole name matches, if the block gives one.
    pub pattern: Option<Pattern>,
    /// The fewest characters a name holds, 1 by default.
    pub min_length: Int,
    /// The most characters a name holds, if the block gives a cap.
    pub max_length: Option<Int>,
    /// Whether the `identifier` rule takes a name that opens with a digit.
    pub leading_digits: bool,
    /// The names no page or folder takes: the block's and `_index`.
    pub reserved: BTreeSet<String>,
}

/// The effective timestamp policy, v1's `_timestamp_policy`.
#[derive(Debug)]
pub struct TimestampPolicy {
    /// The format of a stamp.
    pub format: Format,
    /// The format as the settings give it, or the default it is.
    pub format_text: String,
    /// The zone a stamp is written in.
    pub zone: TzInfo,
    /// The key of the zone, or `None` for UTC.
    pub zone_key: Option<String>,
}

/// The effective map policy, v1's `_map_policy`.
#[derive(Debug)]
pub struct MapPolicy {
    /// The most characters of a desc `map` writes, or `None` for no cut:
    /// v1's `-1`.
    pub desc_limit: Option<Int>,
    /// What indents each level.
    pub indent: String,
    /// What marks a cut desc.
    pub ellipsis: String,
}

/// The effective exclude policy, v1's `_exclude_policy`.
#[derive(Debug)]
pub struct ExcludePolicy {
    /// The patterns as written, in their order.
    pub patterns: Vec<String>,
    /// The patterns, ready to test a path with.
    pub exclusions: Exclusions,
}

/// A folder of `links.external`, one entry of v1's `_links_policy`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkFolder {
    /// The entry as written, which a note names.
    pub folder: String,
    /// The folder, joined onto the root by its text and never resolved.
    pub joined: PathBuf,
}

/// A wiki's settings: the file, read once, and a cell for each block,
/// checked when it is first read.
///
/// A cell keeps its verdict, an error included, so a block read twice is
/// read alike; v1 reads the file again after an error, which differs only
/// where the file changes during the run.
#[derive(Debug)]
pub struct Settings {
    /// The wiki's root, resolved.
    root: PathBuf,
    /// The folders a zone's file is looked for in, `zoneinfo`'s search path.
    tzpath: Vec<PathBuf>,
    file: OnceLock<Result<Members, CheckSettingsError>>,
    naming: OnceLock<Result<NamingPolicy, CheckSettingsError>>,
    timestamp: OnceLock<Result<TimestampPolicy, CheckSettingsError>>,
    map: OnceLock<Result<MapPolicy, CheckSettingsError>>,
    titles: OnceLock<Result<bool, CheckSettingsError>>,
    lint: OnceLock<Result<bool, CheckSettingsError>>,
    exclude: OnceLock<Result<ExcludePolicy, CheckSettingsError>>,
    links: OnceLock<Result<Vec<LinkFolder>, CheckSettingsError>>,
}

impl Settings {
    /// Returns the settings of the wiki at `root`, a resolved path, with
    /// `tzpath` the folders a named zone's file is looked for in. Nothing is
    /// read yet.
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

    /// Returns the settings of the wiki at `root` as [`Settings::new`] does,
    /// with the keys and values `seed` standing for the file, which is never
    /// read: `init` checks the settings it is about to write before the file
    /// stands, as v1 primes its cached `_settings` with them.
    pub fn seeded(root: PathBuf, tzpath: Vec<PathBuf>, seed: Vec<(String, Value)>) -> Self {
        let settings = Self::new(root, tzpath);
        settings
            .file
            .set(Ok(seed))
            .expect("a new cell should take a value");
        settings
    }

    /// Checks every block, in the order `docs/configuration.rst` lists them,
    /// as v1's `_validate_settings` does before a command that reads policy
    /// resolves a scope, walks, emits a notice or writes. The one check that
    /// follows a path in the checkout, of a link folder reached through an
    /// alias, is no part of it: `lint` and `init` make it.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the first block that fails.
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

    /// Returns the keys and values of the file, in its order, as v1's
    /// `_settings` reads them: none where the path holds nothing.
    ///
    /// # Errors
    ///
    /// Returns [`CheckSettingsError::Unreadable`] for a file the filesystem
    /// cannot reach or read, that is no regular file or that opens with a
    /// byte order mark, [`CheckSettingsError::Malformed`] for bytes that are not
    /// UTF-8 and text the strict reader refuses, and
    /// [`CheckSettingsError::NotAnObject`] for a value that is no object.
    pub fn file(&self) -> Result<&[(String, Value)], CheckSettingsError> {
        self.file
            .get_or_init(|| read(&self.root).map(Option::unwrap_or_default))
            .as_deref()
            .map_err(Clone::clone)
    }

    /// Refuses to write under settings another writer has changed. A
    /// concurrent restore of the same defaults leaves the plan valid.
    pub(crate) fn refuse_changed(&self) -> Result<(), CheckSettingsError> {
        let Some(current) = read(&self.root)? else {
            return Err(CheckSettingsError::Changed);
        };
        let planned = self.file()?;
        if current == planned {
            return Ok(());
        }
        // A restore's {} and init's explicit naming defaults agree.
        // As in init, ignore the order of keys even in nested objects.
        let sorted = DumpOptions {
            sort_keys: true,
            ..DumpOptions::default()
        };
        let policy = |mut members: Members| {
            if get(&members, Block::Naming.name()).is_none() {
                members.extend(crate::init::naming_defaults());
            }
            json::dumps(&Value::Dict(members), sorted)
        };
        if policy(current) != policy(planned.to_vec()) {
            return Err(CheckSettingsError::Changed);
        }
        Ok(())
    }

    /// Returns the naming policy, v1's `_naming_policy`.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the naming block.
    pub fn naming(&self) -> Result<&NamingPolicy, CheckSettingsError> {
        cell(&self.naming, || naming_policy(self.block(Block::Naming)?))
    }

    /// Returns the timestamp policy, v1's `_timestamp_policy`.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the timestamp block.
    pub fn timestamp(&self) -> Result<&TimestampPolicy, CheckSettingsError> {
        cell(&self.timestamp, || {
            timestamp_policy(self.block(Block::Timestamp)?, &self.tzpath)
        })
    }

    /// Returns the map policy, v1's `_map_policy`.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the map block.
    pub fn map(&self) -> Result<&MapPolicy, CheckSettingsError> {
        cell(&self.map, || map_policy(self.block(Block::Map)?))
    }

    /// Returns whether every index and page needs an authored title, v1's
    /// `_titles_required`.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the titles block.
    pub fn titles_required(&self) -> Result<bool, CheckSettingsError> {
        cell(&self.titles, || {
            flag(self.block(Block::Titles)?, "required", "titles.required")
        })
        .copied()
    }

    /// Returns whether `lint` fails a stale link, v1's `_lint_strict`.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the lint block.
    pub fn lint_strict(&self) -> Result<bool, CheckSettingsError> {
        cell(&self.lint, || {
            flag(self.block(Block::Lint)?, "strict", "lint.strict")
        })
        .copied()
    }

    /// Returns the exclude patterns, v1's `_exclude_policy`.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the exclude block.
    pub fn exclude(&self) -> Result<&ExcludePolicy, CheckSettingsError> {
        cell(&self.exclude, || {
            exclude_policy(self.block(Block::Exclude)?)
        })
    }

    /// Returns the folders outside the wiki a link may reach, v1's
    /// `_links_policy`: each entry with its folder joined onto the root by
    /// its text, the first spelling of each folder alone.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file or of the links block.
    pub fn links(&self) -> Result<&[LinkFolder], CheckSettingsError> {
        cell(&self.links, || {
            links_policy(self.block(Block::Links)?, &self.root)
        })
        .map(Vec::as_slice)
    }

    /// Returns a `settings_warning` notice for each setting the file holds
    /// to no effect, in the file's order, as v1's `_warn_settings` emits
    /// them: an unknown key, an exclude pattern with a space at either end,
    /// and `naming.leading_digits` false without the `identifier` rule.
    ///
    /// The caller checks the settings first and says the warnings once in a
    /// run, ahead of every other notice.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of the file, or of the naming block
    /// where the warning about `leading_digits` reads it.
    pub fn warnings(&self) -> Result<Vec<Notice>, CheckSettingsError> {
        Ok(self
            .ineffective()?
            .into_iter()
            .map(Ineffective::notice)
            .collect())
    }

    /// Returns what `lint` reports of the settings the file holds to no
    /// effect, each in the file's order: an `unknown_settings_key` issue for
    /// each key no setting has, on the line its warning says, and the
    /// `settings_warning` notice of each other one, as [`Self::warnings`]
    /// returns it.
    ///
    /// # Errors
    ///
    /// Returns the [`CheckSettingsError`] of [`Self::warnings`].
    pub fn lint_warnings(&self) -> Result<(Vec<Issue>, Vec<Notice>), CheckSettingsError> {
        let (unknown, others): (Vec<_>, Vec<_>) = self
            .ineffective()?
            .into_iter()
            .partition(|ineffective| ineffective.unknown);
        Ok((
            unknown.into_iter().map(Ineffective::issue).collect(),
            others.into_iter().map(Ineffective::notice).collect(),
        ))
    }

    /// Returns each setting the file holds to no effect, in the file's
    /// order, with why it has none.
    fn ineffective(&self) -> Result<Vec<Ineffective>, CheckSettingsError> {
        let mut warnings = Vec::new();
        for (key, block) in self.file()? {
            let Some(known) = Block::named(key) else {
                warnings.push(Ineffective::unknown(key.clone()));
                continue;
            };
            let Value::Dict(leaves) = block else {
                continue;
            };
            for (leaf, value) in leaves {
                let dotted = format!("{key}.{leaf}");
                if !known.keys().contains(&leaf.as_str()) {
                    warnings.push(Ineffective::unknown(dotted));
                } else if dotted == "exclude.patterns" {
                    // A pattern is matched as written, so a space at either
                    // end keeps it off the name it was typed beside.
                    let Value::List(patterns) = value else {
                        continue;
                    };
                    for pattern in patterns {
                        let Value::Str(pattern) = pattern else {
                            continue;
                        };
                        if pattern.as_str() != text::strip_chars(pattern, " ") {
                            let reason = format!(
                                "{dotted} entry {} starts or ends with a space (the space is part of the pattern)",
                                repr::py_repr(pattern)
                            );
                            warnings.push(Ineffective::known(dotted.clone(), reason));
                        }
                    }
                } else if (dotted == "naming.leading_digits")
                    && (*value == Value::Bool(false))
                    && !self.naming()?.validate.contains(&Predicate::Identifier)
                {
                    let reason = format!(
                        "{dotted} is false without 'identifier' in naming.validate (it has no effect)"
                    );
                    warnings.push(Ineffective::known(dotted, reason));
                }
            }
        }
        Ok(warnings)
    }

    /// Returns the naming rule `name` breaks, or `None` for a valid name, as
    /// v1's `_name_violation` does.
    ///
    /// # Errors
    ///
    /// Returns [`ValidateNameError::Settings`] for the error of the naming block,
    /// and [`ValidateNameError::Search`] where `naming.pattern` runs out of the
    /// backtracking engine's stack on the name, where v1 answers.
    pub fn name_violation(&self, name: &str) -> Result<Option<Violation>, ValidateNameError> {
        let policy = self.naming()?;
        // Reject empty, over-long, non-printable and hidden names.
        let length = Int::from(text::len(name));
        if length < policy.min_length {
            return Ok(Some(Violation::Short(policy.min_length.clone())));
        }
        if let Some(max_length) = &policy.max_length
            && (length > *max_length)
        {
            return Ok(Some(Violation::Long(max_length.clone())));
        }
        if !text::isprintable(name) || name.starts_with('.') {
            return Ok(Some(Violation::Hidden));
        }
        // Reject reserved names and any denied character.
        if policy.reserved.contains(name) {
            return Ok(Some(Violation::Reserved));
        }
        if name.chars().any(|char| policy.deny.contains(&char)) {
            return Ok(Some(Violation::Denied));
        }
        // Apply the rules to the name less the allowed characters.
        let probe: String = name
            .chars()
            .filter(|char| !policy.allow.contains(char))
            .collect();
        for &predicate in &policy.validate {
            let valid = match predicate {
                Predicate::Identifier if policy.leading_digits => {
                    text::isidentifier(&format!("_{probe}"))
                }
                Predicate::Identifier => text::isidentifier(&probe),
                Predicate::Ascii => probe.is_ascii(),
                Predicate::Alpha => text::isalpha(&probe),
                Predicate::Alphanum => text::isalnum(&probe),
            };
            if !valid {
                return Ok(Some(Violation::Rule(predicate)));
            }
        }
        // Apply the full-match regex.
        if let Some(pattern) = &policy.pattern {
            let matched =
                pattern
                    .try_fullmatch(name)
                    .map_err(|source| ValidateNameError::Search {
                        pattern: as_json(&Value::Str(pattern.as_str().to_owned())),
                        name: as_json(&Value::Str(name.to_owned())),
                        source,
                    })?;
            if matched.is_none() {
                return Ok(Some(Violation::Unmatched));
            }
        }
        Ok(None)
    }

    /// Returns whether `name` follows the naming policy, as v1's
    /// `validate_name` does.
    ///
    /// # Errors
    ///
    /// Returns the [`ValidateNameError`] of [`Settings::name_violation`].
    pub fn validate_name(&self, name: &str) -> Result<bool, ValidateNameError> {
        Ok(self.name_violation(name)?.is_none())
    }

    /// Returns the members of `block` in the file, none where the file does
    /// not name it, as v1's `self._settings.get(block, {})` reads them.
    fn block(&self, block: Block) -> Result<&[(String, Value)], CheckSettingsError> {
        match get(self.file()?, block.name()) {
            None => Ok(&[]),
            Some(Value::Dict(members)) => Ok(members),
            Some(_) => Err(CheckSettingsError::Block(block)),
        }
    }
}

/// The rule a name breaks, v1's words for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    /// The name is shorter than `naming.min_length`.
    Short(Int),
    /// The name is longer than `naming.max_length`.
    Long(Int),
    /// The name holds a character that does not print, or opens with a dot.
    Hidden,
    /// The name is reserved.
    Reserved,
    /// The name holds a denied character.
    Denied,
    /// The name less the allowed characters fails a rule of
    /// `naming.validate`.
    Rule(Predicate),
    /// The name does not match `naming.pattern` whole.
    Unmatched,
    /// The name is empty or white space alone, which `new` refuses before
    /// the policy.
    Blank,
    /// The name opens or ends with white space, which `new` refuses before
    /// the policy: it is lost wherever the name is typed.
    Padded,
}

impl fmt::Display for Violation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short(min_length) => write!(formatter, "shorter than {min_length} character(s)"),
            Self::Long(max_length) => write!(formatter, "longer than {max_length} character(s)"),
            Self::Hidden => formatter.write_str("non-printable or a leading-dot name"),
            Self::Reserved => formatter.write_str("a reserved name"),
            Self::Denied => formatter.write_str("contains a denied character"),
            Self::Rule(predicate) => write!(formatter, "fails the '{}' rule", predicate.name()),
            Self::Unmatched => formatter.write_str("does not match the required pattern"),
            Self::Blank => formatter.write_str("a blank name"),
            Self::Padded => formatter.write_str("opens or ends with white space"),
        }
    }
}

/// Why a name was not judged.
#[derive(Debug, thiserror::Error)]
pub enum ValidateNameError {
    /// The naming block fails its check.
    #[error(transparent)]
    Settings(#[from] CheckSettingsError),
    /// `naming.pattern` runs out of the backtracking engine's stack on the
    /// name, where Python's engine answers.
    #[error("cannot match naming.pattern {pattern} of {SETTINGS} against the name {name}")]
    Search {
        /// The pattern, as `as_json` prints it.
        pattern: String,
        /// The name, as `as_json` prints it.
        name: String,
        /// The error of the search.
        #[source]
        source: SearchError,
    },
}

/// Why the settings fail their check: v1's message for each, but for the
/// input the engine refuses where v1 runs it.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CheckSettingsError {
    /// The file changed after the run read its policy.
    #[error("{SETTINGS} changed during the run. Rerun the command.")]
    Changed,
    /// The file cannot be read: why, in v1's words or the platform's.
    #[error("Cannot read {SETTINGS} ({0}).")]
    Unreadable(String),
    /// The file is not UTF-8, or not strict JSON: why, in v1's words or the
    /// reader's.
    #[error("Malformed JSON in {SETTINGS}: {0}")]
    Malformed(String),
    /// The file holds a value that is no object.
    #[error("{SETTINGS} must be a JSON object.")]
    NotAnObject,
    /// A block is no object.
    #[error("The {0} block must be a JSON object in {SETTINGS}.")]
    Block(Block),
    /// A key holds a value of the wrong kind or range.
    #[error("{key} must {rule}, got {value} in {SETTINGS}.")]
    Value {
        /// The key, or the key's entry.
        key: &'static str,
        /// What the value must be or do.
        rule: &'static str,
        /// The value, as `as_json` prints it.
        value: String,
    },
    /// `naming.validate` names a rule there is none of.
    #[error(
        "Unknown naming predicate {} (must be one of ascii, alpha, alphanum, identifier) in {SETTINGS}.",
        repr::py_repr(.0)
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
    /// Python's `re` rejects `naming.pattern`: its text for the error.
    #[error("naming.pattern in {SETTINGS} is not a valid regex: {}", path::diagnostic(.0))]
    InvalidPattern(String),
    /// Python's parser reads a number of `naming.pattern` past the digits
    /// `int` reads, and raises a `ValueError` of its own, which v1 prints as
    /// it is: its text.
    #[error("{0}")]
    PatternDigits(String),
    /// `naming.pattern` is a regex Python compiles and the engine does not
    /// run.
    #[error("naming.pattern of {SETTINGS} is a regex this engine does not run")]
    UnsupportedPattern(#[source] Arc<CompileError>),
    /// A `%` of `timestamp.format` opens no directive wiki takes.
    #[error(
        "Unsupported timestamp.format directive {} (must be one of %Y, %m, %d, %H, %M, %S, %z, %:z, %%), got {format} in {SETTINGS}.",
        repr::py_repr(.directive)
    )]
    Directive {
        /// The `%` and the character after it.
        directive: String,
        /// The format, as `as_json` prints it.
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
        /// The format, as `as_json` prints it.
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
        /// The format, as `as_json` prints it.
        format: String,
    },
    /// No zone file is found for `timestamp.timezone`.
    #[error("Unknown timestamp.timezone {} in {SETTINGS}.", repr::py_repr(.key))]
    UnknownZone {
        /// The key.
        key: String,
        /// Whether the key is one `zoneinfo` takes and no folder of the
        /// search path holds a file of: v1 then reads the zone from the
        /// `tzdata` package where the interpreter has one, which the engine
        /// cannot see.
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
        /// Why, in v1's words.
        reason: String,
    },
    /// An exclude pattern breaks the grammar of a pattern.
    #[error("Invalid exclude.patterns pattern {}: {reason} in {SETTINGS}.", repr::py_repr(.pattern))]
    ExcludePattern {
        /// The pattern.
        pattern: String,
        /// What it breaks.
        reason: ExcludeReason,
    },
    /// A link folder breaks the grammar of a folder, or names one inside
    /// the wiki, by its text or through a link.
    #[error("Invalid links.external folder {}: {reason} in {SETTINGS}.", repr::py_repr(.folder))]
    LinkFolder {
        /// The folder, as written.
        folder: String,
        /// What it breaks.
        reason: LinkReason,
    },
}

/// What an exclude pattern breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludeReason {
    /// It is empty, or white space.
    Empty,
    /// It opens with `!`.
    Negation,
    /// It holds a backslash.
    Backslash,
    /// It holds `[^`.
    CaretClass,
    /// A segment of it is empty.
    EmptySegment,
    /// A segment of it is `.` or `..`.
    DotSegment,
}

impl fmt::Display for ExcludeReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "empty or whitespace-only pattern",
            Self::Negation => "negation ('!') is not supported",
            Self::Backslash => r"use '/' as the separator (no '\')",
            Self::CaretClass => "'[^' does not negate a class (use '[!...]')",
            Self::EmptySegment => "empty segment ('//')",
            Self::DotSegment => "'.' and '..' segments are not allowed",
        })
    }
}

/// What a link folder breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkReason {
    /// It is empty, or white space.
    Empty,
    /// It opens with `/` or `~`.
    Absolute,
    /// It holds a backslash.
    Backslash,
    /// It holds a character no wikilink target carries.
    Unlinkable,
    /// A segment of it is empty.
    EmptySegment,
    /// A segment of it is `.`.
    DotSegment,
    /// A `..` segment follows a name.
    LateClimb,
    /// It names the filesystem's root.
    Filesystem,
    /// It names a folder inside the root.
    Inside,
    /// A link on its path leads into the root.
    Alias,
}

impl fmt::Display for LinkReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "empty or whitespace-only path",
            Self::Absolute => {
                "absolute and '~' paths are not allowed (use a path relative to the wiki root)"
            }
            Self::Backslash => r"use '/' as the separator (no '\')",
            Self::Unlinkable => {
                "contains '#', '|', '[', ']', or a NUL character, which no wikilink target can carry"
            }
            Self::EmptySegment => "empty segment ('//')",
            Self::DotSegment => "'.' segments are not allowed",
            Self::LateClimb => "'..' segments are allowed only at the start",
            Self::Filesystem => "names the whole filesystem",
            Self::Inside => "inside the wiki root (in-wiki links need no allowlist)",
            Self::Alias => "resolves inside the wiki root through an alias",
        })
    }
}

/// A setting the settings file holds to no effect.
struct Ineffective {
    /// The key of the setting, dotted below its block.
    key: String,
    /// Why it has no effect, in v1's words.
    reason: String,
    /// Whether no setting has the key.
    unknown: bool,
}

impl Ineffective {
    /// Returns the key `key`, which no setting has.
    fn unknown(key: String) -> Self {
        let reason = format!("unknown key {} (ignored)", repr::py_repr(&key));
        Self {
            key,
            reason,
            unknown: true,
        }
    }

    /// Returns the setting of `key`, which has no effect for `reason`.
    fn known(key: String, reason: String) -> Self {
        Self {
            key,
            reason,
            unknown: false,
        }
    }

    /// Returns the `unknown_settings_key` issue of the setting, on the line
    /// its notice says.
    fn issue(self) -> Issue {
        let line = format!("{SETTINGS}: {}", self.reason);
        Issue::new(IssueKind::UnknownSettingsKey, SETTINGS, line).with("key", self.key)
    }

    /// Returns the `settings_warning` notice of the setting.
    fn notice(self) -> Notice {
        Notice::SettingsWarning {
            path: SETTINGS.to_owned(),
            key: self.key,
            reason: self.reason,
        }
    }
}

/// Returns a wrong value as an error prints it, v1's `_as_json`: as JSON,
/// in the file's own notation, cut at 80 characters.
fn as_json(value: &Value) -> String {
    let mut text = json::dumps(value, DumpOptions::default());
    // NOTE: The text escapes every character past ASCII, so a byte is a
    // character.
    if text.len() > VALUE_CHARS {
        text.truncate(VALUE_CHARS);
        text.push_str("...");
    }
    text
}

/// Returns the verdict of a cell, checking its block the first time.
fn cell<T>(
    cell: &OnceLock<Result<T, CheckSettingsError>>,
    check: impl FnOnce() -> Result<T, CheckSettingsError>,
) -> Result<&T, CheckSettingsError> {
    cell.get_or_init(check).as_ref().map_err(Clone::clone)
}

/// Reads the settings below `root`, returning `None` for an absent file.
fn read(root: &Path) -> Result<Option<Members>, CheckSettingsError> {
    // NOTE: Only a path that holds nothing is an absent file: one the
    // filesystem cannot reach, behind a loop of links or a folder that
    // cannot be searched, is unreadable, never read as all defaults.
    let bytes = match read::read_regular(root, Path::new(SETTINGS)) {
        Ok(bytes) => bytes,
        Err(ReadError::Os { error, .. }) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(ReadError::Os { error, .. })
            if !matches!(error.raw_os_error(), Some(libc::ENXIO | libc::EOPNOTSUPP)) =>
        {
            let reason = error
                .raw_os_error()
                .map_or_else(|| error.to_string(), codec::strerror);
            return Err(CheckSettingsError::Unreadable(reason));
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

/// Returns the value of `key` among `members`, as `dict.get` does.
fn get<'v>(members: &'v [(String, Value)], key: &str) -> Option<&'v Value> {
    members
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

/// Returns whether `value` is true as Python's `bool` reads it.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Int(int) => int.as_str() != "0",
        Value::Float(double) => *double != 0.0,
        Value::Str(text) => !text.is_empty(),
        Value::List(items) => !items.is_empty(),
        Value::Dict(members) => !members.is_empty(),
    }
}

/// Returns the error of a value of the wrong kind or range.
fn wrong(key: &'static str, rule: &'static str, value: &Value) -> CheckSettingsError {
    CheckSettingsError::Value {
        key,
        rule,
        value: as_json(value),
    }
}

/// Checks the naming block, as v1's `_naming_policy` does.
fn naming_policy(block: &[(String, Value)]) -> Result<NamingPolicy, CheckSettingsError> {
    // Read the block over the defaults.
    let empty_list = Value::List(Vec::new());
    let empty_text = Value::Str(String::new());
    let leading = Value::Bool(true);
    let read = |key: &str| get(block, key);
    // Check the rules.
    let validate = read("validate").unwrap_or(&empty_list);
    let Value::List(names) = validate else {
        return Err(wrong(
            "naming.validate",
            "be a list of predicate names",
            validate,
        ));
    };
    let mut predicates = Vec::new();
    for name in names {
        let Value::Str(name) = name else {
            return Err(wrong("naming.validate entry", "be a string", name));
        };
        let predicate = Predicate::ALL
            .into_iter()
            .find(|predicate| predicate.name() == name)
            .ok_or_else(|| CheckSettingsError::Predicate(name.clone()))?;
        predicates.push(predicate);
    }
    // `min_length` is 1 by default, and any value an int of 1 or more: a
    // boolean is no int here.
    let min_length = match read("min_length") {
        None | Some(Value::Null) => Int::from(1_usize),
        Some(Value::Int(int)) if *int >= Int::from(1_usize) => int.clone(),
        Some(value) => return Err(wrong("naming.min_length", "be an int >= 1 or null", value)),
    };
    // `max_length` is no cap, or an int of 1 or more.
    let max_length = match read("max_length") {
        None | Some(Value::Null) => None,
        Some(Value::Int(int)) if *int >= Int::from(1_usize) => {
            // A minimum above the maximum admits no name at all.
            if min_length > *int {
                return Err(CheckSettingsError::Lengths {
                    min_length,
                    max_length: int.clone(),
                });
            }
            Some(int.clone())
        }
        Some(value) => return Err(wrong("naming.max_length", "be an int >= 1 or null", value)),
    };
    // `deny` and `allow` are strings, and `reserved` is a list of names.
    let deny = read("deny").unwrap_or(&empty_text);
    let Value::Str(deny) = deny else {
        return Err(wrong("naming.deny", "be a string of characters", deny));
    };
    let allow = read("allow").unwrap_or(&empty_text);
    let Value::Str(allow) = allow else {
        return Err(wrong("naming.allow", "be a string of characters", allow));
    };
    let reserved = read("reserved").unwrap_or(&empty_list);
    let Value::List(entries) = reserved else {
        return Err(wrong("naming.reserved", "be a list of strings", reserved));
    };
    let mut names = BTreeSet::new();
    for entry in entries {
        let Value::Str(entry) = entry else {
            return Err(wrong("naming.reserved entry", "be a string", entry));
        };
        names.insert(entry.clone());
    }
    let leading_digits = read("leading_digits").unwrap_or(&leading);
    let Value::Bool(leading_digits) = *leading_digits else {
        return Err(wrong(
            "naming.leading_digits",
            "be a boolean",
            leading_digits,
        ));
    };
    // Always deny the structural characters, and reserve the index's stem.
    let mut denied: BTreeSet<char> = deny.chars().collect();
    denied.extend(ALWAYS_DENIED);
    names.insert(ALWAYS_RESERVED.to_owned());
    // Compile the full-match regex.
    let pattern =
        match read("pattern") {
            None | Some(Value::Null) => None,
            Some(Value::Str(text)) => Some(Pattern::new(text, Flags::default()).map_err(
                |error| match error {
                    CompileError::Invalid { .. } => {
                        CheckSettingsError::InvalidPattern(error.to_string())
                    }
                    CompileError::Digits(_) => CheckSettingsError::PatternDigits(error.to_string()),
                    CompileError::Unsupported { .. } | CompileError::Native(_) => {
                        CheckSettingsError::UnsupportedPattern(Arc::new(error))
                    }
                },
            )?),
            Some(value) => return Err(wrong("naming.pattern", "be a string or null", value)),
        };
    Ok(NamingPolicy {
        validate: predicates,
        allow: allow.chars().collect(),
        deny: denied,
        pattern,
        min_length,
        max_length,
        leading_digits,
        reserved: names,
    })
}

/// Checks the timestamp block, as v1's `_timestamp_policy` does, with
/// `tzpath` the folders a named zone's file is looked for in.
fn timestamp_policy(
    block: &[(String, Value)],
    tzpath: &[PathBuf],
) -> Result<TimestampPolicy, CheckSettingsError> {
    // An authored format passes as written. The default's literal `Z`
    // states UTC, so a named zone takes the format that writes the offset.
    let authored = get(block, "format");
    let timezone = get(block, "timezone");
    let default = if timezone.is_some_and(truthy) {
        ZONED_FORMAT
    } else {
        UTC_FORMAT
    };
    let format = match authored {
        Some(Value::Str(text)) => text.as_str(),
        None => default,
        Some(value) => return Err(wrong("timestamp.format", "be a string", value)),
    };
    let quoted = || as_json(&Value::Str(format.to_owned()));
    // A length far above any real format, and far below the size at which a
    // regex engine with a smaller limit than Python's refuses the pattern a
    // stamp is read back by, so every reader of the wiki takes it.
    if format.chars().count() > STAMP_FORMAT_MAX {
        return Err(CheckSettingsError::Value {
            key: "timestamp.format",
            rule: "be 1024 characters or fewer",
            value: quoted(),
        });
    }
    // A blank or broken line would break the block it is written in.
    if text::strip(format).is_empty() || format.contains(['\n', '\r']) {
        return Err(CheckSettingsError::Value {
            key: "timestamp.format",
            rule: "render a single non-empty line",
            value: quoted(),
        });
    }
    // A NUL cuts a C string short, and never reads back from a block.
    if format.contains('\0') {
        return Err(CheckSettingsError::Value {
            key: "timestamp.format",
            rule: "not hold a NUL character",
            value: quoted(),
        });
    }
    // Every `%` opens a directive of the list, so one that ends the format
    // opens none.
    for directive in TIMESTAMP_DIRECTIVE.finditer(format) {
        if !STAMP_DIRECTIVES.contains(&directive.as_str()) {
            return Err(CheckSettingsError::Directive {
                directive: directive.as_str().to_owned(),
                format: quoted(),
            });
        }
    }
    // No digit may follow an offset: a rule for every stamp, where the
    // read-back below samples two.
    let tokens: Vec<&str> = TIMESTAMP_TOKEN
        .finditer(format)
        .map(|token| token.as_str())
        .collect();
    for pair in tokens.windows(2) {
        if STAMP_OFFSETS.contains(&pair[0]) && STAMP_DIGITS.contains(&pair[1]) {
            return Err(CheckSettingsError::OffsetDigit {
                offset: pair[0].to_owned(),
                pair: pair.concat(),
                format: quoted(),
            });
        }
    }
    let key = match timezone {
        None | Some(Value::Null) => None,
        Some(Value::Str(key)) => Some(key.as_str()).filter(|key| !key.is_empty()),
        Some(value) => return Err(wrong("timestamp.timezone", "be a string or null", value)),
    };
    let zone = match key {
        Some(key) => timestamp_zone(key, tzpath)?,
        None => TzInfo::UTC,
    };
    let parsed =
        Format::new(format).expect("a format of the directives the check takes should read");
    // An authored format reads back the stamp it writes, or lint fails
    // every stamp of the wiki; the defaults read back in every zone.
    if authored.is_some() {
        for probe in STAMP_PROBES {
            let stamp = DateTime::fromtimestamp(probe, &zone)
                .expect("a probe instant should fall in the years Python's datetime holds")
                .strftime(&parsed);
            let reread = match DateTime::strptime(&stamp, &parsed) {
                Ok(moment) => Some(moment.strftime(&parsed)),
                Err(StrptimeError::Uncompiled(error)) => {
                    panic!("a format within the length limit should compile: {error}")
                }
                Err(_) => None,
            };
            if reread.as_deref() != Some(stamp.as_str()) {
                return Err(CheckSettingsError::ReadBack {
                    stamp,
                    format: quoted(),
                });
            }
        }
    }
    Ok(TimestampPolicy {
        format: parsed,
        format_text: format.to_owned(),
        zone,
        zone_key: key.map(str::to_owned),
    })
}

/// Returns the zone `timestamp.timezone` names, as v1's `_timestamp_zone`
/// does: the zone file of the key on the search path `tzpath`, if it can
/// write stamps.
fn timestamp_zone(key: &str, tzpath: &[PathBuf]) -> Result<TzInfo, CheckSettingsError> {
    TzInfo::zoneinfo(key, tzpath).map_err(|error| match error.reason() {
        Some(reason) => CheckSettingsError::UnusableZone {
            key: key.to_owned(),
            reason,
        },
        None => CheckSettingsError::UnknownZone {
            key: key.to_owned(),
            missing: matches!(error, ZoneInfoError::NotFound { .. }),
        },
    })
}

/// Checks the map block, as v1's `_map_policy` does.
fn map_policy(block: &[(String, Value)]) -> Result<MapPolicy, CheckSettingsError> {
    // `desc_limit` cuts each desc; -1, null or none leaves it whole.
    let desc_limit = match get(block, "desc_limit") {
        None | Some(Value::Null) => None,
        Some(Value::Int(int)) if *int == Int::from(-1_i64) => None,
        Some(Value::Int(int)) if *int > Int::from(-1_i64) => Some(int.clone()),
        Some(value) => return Err(wrong("map.desc_limit", "be an int >= -1 or null", value)),
    };
    let indent = text_or(block, "indent", "  ", "map.indent")?;
    let ellipsis = text_or(block, "ellipsis", "...", "map.ellipsis")?;
    Ok(MapPolicy {
        desc_limit,
        indent,
        ellipsis,
    })
}

/// Returns the text `key` of `block` holds, or `default` where it holds
/// none; `dotted` names the key in an error.
fn text_or(
    block: &[(String, Value)],
    key: &str,
    default: &str,
    dotted: &'static str,
) -> Result<String, CheckSettingsError> {
    match get(block, key) {
        None => Ok(default.to_owned()),
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(value) => Err(wrong(dotted, "be a string", value)),
    }
}

/// Returns the flag `key` of `block` holds, false by default; `dotted`
/// names the key in an error. v1's `_titles_required` and `_lint_strict`.
fn flag(
    block: &[(String, Value)],
    key: &str,
    dotted: &'static str,
) -> Result<bool, CheckSettingsError> {
    match get(block, key) {
        None => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(value) => Err(wrong(dotted, "be a boolean", value)),
    }
}

/// Checks the exclude block, as v1's `_exclude_policy` does.
fn exclude_policy(block: &[(String, Value)]) -> Result<ExcludePolicy, CheckSettingsError> {
    let empty = Value::List(Vec::new());
    let value = get(block, "patterns").unwrap_or(&empty);
    let Value::List(entries) = value else {
        return Err(wrong(
            "exclude.patterns",
            "be a list of glob strings",
            value,
        ));
    };
    // The checks follow the grammar the glob reader takes: one trailing `/`
    // dropped, and a leading `/` that anchors the pattern at the root.
    let mut patterns = Vec::new();
    for entry in entries {
        let Value::Str(pattern) = entry else {
            return Err(wrong("exclude.patterns entry", "be a string", entry));
        };
        let stripped = pattern.strip_suffix('/').unwrap_or(pattern);
        let body = stripped.strip_prefix('/').unwrap_or(stripped);
        let mut segments = body.split('/');
        let reason = if text::strip(stripped).is_empty() {
            Some(ExcludeReason::Empty)
        } else if pattern.starts_with('!') {
            Some(ExcludeReason::Negation)
        } else if pattern.contains('\\') {
            Some(ExcludeReason::Backslash)
        } else if pattern.contains("[^") {
            Some(ExcludeReason::CaretClass)
        } else if segments.clone().any(str::is_empty) {
            Some(ExcludeReason::EmptySegment)
        } else if segments.any(|segment| (segment == ".") || (segment == "..")) {
            Some(ExcludeReason::DotSegment)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(CheckSettingsError::ExcludePattern {
                pattern: pattern.clone(),
                reason,
            });
        }
        patterns.push(pattern.clone());
    }
    let exclusions = Exclusions::new(patterns.clone());
    Ok(ExcludePolicy {
        patterns,
        exclusions,
    })
}

/// Checks the links block, as v1's `_links_policy` does, for the wiki at
/// `root`.
fn links_policy(
    block: &[(String, Value)],
    root: &Path,
) -> Result<Vec<LinkFolder>, CheckSettingsError> {
    let empty = Value::List(Vec::new());
    let value = get(block, "external").unwrap_or(&empty);
    let Value::List(entries) = value else {
        return Err(wrong("links.external", "be a list of folder paths", value));
    };
    // The segment grammar is the exclude patterns', but here leading `..`
    // segments are the point: a folder inside the root needs no allowlist.
    let mut folders: Vec<LinkFolder> = Vec::new();
    for entry in entries {
        let Value::Str(folder) = entry else {
            return Err(wrong("links.external entry", "be a string", entry));
        };
        let stripped = folder.strip_suffix('/').unwrap_or(folder);
        let segments: Vec<&str> = stripped.split('/').collect();
        let climb = segments
            .iter()
            .take_while(|segment| **segment == "..")
            .count();
        let invalid = |reason| CheckSettingsError::LinkFolder {
            folder: folder.clone(),
            reason,
        };
        if text::strip(stripped).is_empty() {
            return Err(invalid(LinkReason::Empty));
        }
        if stripped.starts_with(['/', '~']) {
            return Err(invalid(LinkReason::Absolute));
        }
        if folder.contains('\\') {
            return Err(invalid(LinkReason::Backslash));
        }
        if folder.contains(['#', '|', '[', ']', '\0']) {
            return Err(invalid(LinkReason::Unlinkable));
        }
        if segments.contains(&"") {
            return Err(invalid(LinkReason::EmptySegment));
        }
        if segments.contains(&".") {
            return Err(invalid(LinkReason::DotSegment));
        }
        if segments[climb..].contains(&"..") {
            return Err(invalid(LinkReason::LateClimb));
        }
        // NOTE: v1 joins the text onto the root and normalizes it. The
        // checks above leave a relative path of `..` segments and then
        // names, so the join climbs from the root and descends, never above
        // the filesystem's root.
        let mut joined = root.to_path_buf();
        for _ in 0..climb {
            joined.pop();
        }
        joined.extend(&segments[climb..]);
        if joined.parent().is_none() {
            return Err(invalid(LinkReason::Filesystem));
        }
        if joined.starts_with(root) {
            return Err(invalid(LinkReason::Inside));
        }
        // One folder, one entry: another spelling of it adds nothing.
        if folders.iter().any(|seen| seen.joined == joined) {
            continue;
        }
        folders.push(LinkFolder {
            folder: folder.clone(),
            joined,
        });
    }
    Ok(folders)
}
