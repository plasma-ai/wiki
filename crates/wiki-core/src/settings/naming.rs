//! Page and folder names. The defaults written by `init` also fill in
//! missing settings when a wiki supplies only part of the naming block.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use wiki_pytext::json::Int;
use wiki_pytext::json::Value;
use wiki_pytext::re::CompileError;
use wiki_pytext::re::Flags;
use wiki_pytext::re::Pattern;
use wiki_pytext::re::SearchError;
use wiki_pytext::text;

use crate::settings;
use crate::settings::Block;
use crate::settings::CheckSettingsError;
use crate::settings::LINK_DELIMITERS;
use crate::settings::SETTINGS;
use crate::walk::index_stem;

/// File order for the block written by `init`.
static DEFAULTS: &[(&str, Value)] = &[
    ("validate", Value::List(Vec::new())),
    ("allow", Value::Str(String::new())),
    ("deny", Value::Str(String::new())),
    ("pattern", Value::Null),
    ("min_length", Value::Null),
    ("max_length", Value::Null),
    ("leading_digits", Value::Bool(true)),
    ("reserved", Value::List(Vec::new())),
];

/// Returns the complete naming block for a new wiki.
pub fn naming_defaults() -> Vec<(String, Value)> {
    let naming = DEFAULTS
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect();
    vec![(Block::Naming.name().to_owned(), Value::Dict(naming))]
}

pub(super) fn default_for(key: &str) -> Option<&'static Value> {
    DEFAULTS
        .iter()
        .find_map(|(name, value)| (*name == key).then_some(value))
}

/// The naming rules, including the restrictions required by the index and link syntax.
#[derive(Debug)]
pub struct NamingPolicy {
    /// The predicates to test in order after removing allowed characters.
    pub validate: Vec<Predicate>,
    /// Characters to skip when testing the predicates.
    pub allow: BTreeSet<char>,
    /// Forbidden characters, including path and link delimiters.
    pub deny: BTreeSet<char>,
    /// A pattern the entire original name must match.
    pub pattern: Option<Pattern>,
    /// Minimum length in characters. A null setting means one character.
    pub min_length: Int,
    /// Maximum length in characters, if limited.
    pub max_length: Option<Int>,
    /// Whether the `identifier` rule accepts a leading digit.
    pub leading_digits: bool,
    /// Forbidden names, including the index stem.
    pub reserved: BTreeSet<String>,
}

impl NamingPolicy {
    pub(super) fn parse(block: &[(String, Value)]) -> Result<Self, CheckSettingsError> {
        let read = |key| {
            settings::get(block, key)
                .or_else(|| default_for(key))
                .expect("each naming key should have a default")
        };

        let predicates = settings::list(
            read("validate"),
            "naming.validate",
            "be a list of predicate names",
        )?;
        let mut validate = Vec::new();
        for entry in predicates {
            let name = settings::string(entry, "naming.validate entry")?;
            let predicate = Predicate::ALL
                .into_iter()
                .find(|predicate| predicate.name() == name)
                .ok_or_else(|| CheckSettingsError::Predicate(name.to_owned()))?;
            validate.push(predicate);
        }

        let min_length =
            length(read("min_length"), "naming.min_length")?.unwrap_or_else(|| Int::from(1_usize));
        let max_length = length(read("max_length"), "naming.max_length")?;
        if let Some(max_length) = &max_length
            && min_length > *max_length
        {
            return Err(CheckSettingsError::Lengths {
                min_length,
                max_length: max_length.clone(),
            });
        }

        let mut deny = characters(read("deny"), "naming.deny")?;
        deny.insert('/');
        deny.extend(LINK_DELIMITERS);
        let allow = characters(read("allow"), "naming.allow")?;

        let mut reserved = BTreeSet::new();
        for entry in settings::list(read("reserved"), "naming.reserved", "be a list of strings")? {
            reserved.insert(settings::string(entry, "naming.reserved entry")?.to_owned());
        }
        reserved.insert(index_stem().to_owned());

        let leading_digits = settings::flag(read("leading_digits"), "naming.leading_digits")?;
        let pattern = match read("pattern") {
            Value::Null => None,
            Value::Str(pattern) => Some(compile(pattern)?),
            value => {
                return Err(settings::wrong(
                    "naming.pattern",
                    "be a string or null",
                    value,
                ));
            }
        };
        Ok(Self {
            validate,
            allow,
            deny,
            pattern,
            min_length,
            max_length,
            leading_digits,
            reserved,
        })
    }

    /// Only the predicates see a name stripped of allowed characters.
    pub(super) fn violation(&self, name: &str) -> Result<Option<Violation>, ValidateNameError> {
        let length = Int::from(text::len(name));
        if length < self.min_length {
            return Ok(Some(Violation::Short(self.min_length.clone())));
        }
        if let Some(max_length) = &self.max_length
            && length > *max_length
        {
            return Ok(Some(Violation::Long(max_length.clone())));
        }
        if !text::isprintable(name) || name.starts_with('.') {
            return Ok(Some(Violation::Hidden));
        }
        if self.reserved.contains(name) {
            return Ok(Some(Violation::Reserved));
        }
        if name.chars().any(|char| self.deny.contains(&char)) {
            return Ok(Some(Violation::Denied));
        }
        if !self.validate.is_empty() {
            let stripped: String = name
                .chars()
                .filter(|char| !self.allow.contains(char))
                .collect();
            for &predicate in &self.validate {
                if !predicate.accepts(&stripped, self.leading_digits) {
                    return Ok(Some(Violation::Rule(predicate)));
                }
            }
        }
        if let Some(pattern) = &self.pattern {
            let matched =
                pattern
                    .try_fullmatch(name)
                    .map_err(|source| ValidateNameError::Search {
                        pattern: settings::quoted(pattern.as_str()),
                        name: settings::quoted(name),
                        source,
                    })?;
            if matched.is_none() {
                return Ok(Some(Violation::Unmatched));
            }
        }
        Ok(None)
    }
}

fn length(value: &Value, key: &'static str) -> Result<Option<Int>, CheckSettingsError> {
    match value {
        Value::Null => Ok(None),
        Value::Int(length) if *length >= Int::from(1_usize) => Ok(Some(length.clone())),
        _ => Err(settings::wrong(key, "be an int >= 1 or null", value)),
    }
}

fn characters(value: &Value, key: &'static str) -> Result<BTreeSet<char>, CheckSettingsError> {
    match value {
        Value::Str(chars) => Ok(chars.chars().collect()),
        _ => Err(settings::wrong(key, "be a string of characters", value)),
    }
}

fn compile(pattern: &str) -> Result<Pattern, CheckSettingsError> {
    Pattern::new(pattern, Flags::default()).map_err(|error| match error {
        CompileError::Invalid { .. } => CheckSettingsError::InvalidPattern(error.to_string()),
        CompileError::Digits(_) => CheckSettingsError::PatternDigits(error.to_string()),
        CompileError::Unsupported { .. } | CompileError::Native(_) => {
            CheckSettingsError::UnsupportedPattern(Arc::new(error))
        }
    })
}

/// A Python string test selected by `naming.validate`.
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
    /// The order used in the diagnostic for an unknown predicate.
    pub(super) const ALL: [Self; 4] = [Self::Ascii, Self::Alpha, Self::Alphanum, Self::Identifier];

    /// Returns the rule's name in the file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::Alpha => "alpha",
            Self::Alphanum => "alphanum",
            Self::Identifier => "identifier",
        }
    }

    fn accepts(self, name: &str, leading_digits: bool) -> bool {
        match self {
            Self::Ascii => name.is_ascii(),
            Self::Alpha => text::isalpha(name),
            Self::Alphanum => text::isalnum(name),
            // A prefix lets every character use the identifier continuation rules.
            Self::Identifier if leading_digits => text::isidentifier(&format!("_{name}")),
            Self::Identifier => text::isidentifier(name),
        }
    }
}

/// The first rule a name breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Violation {
    /// The name is shorter than `naming.min_length`.
    Short(Int),
    /// The name is longer than `naming.max_length`.
    Long(Int),
    /// The name contains a non-printable character or starts with a dot.
    Hidden,
    /// The name is reserved.
    Reserved,
    /// The name contains a denied character.
    Denied,
    /// The name fails a predicate after removing allowed characters.
    Rule(Predicate),
    /// The entire name must match `naming.pattern`.
    Unmatched,
    /// `new` rejects empty and whitespace-only names before applying the policy.
    Blank,
    /// `new` rejects leading or trailing whitespace before applying the policy.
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

/// A failure to evaluate the naming rules.
#[derive(Debug, thiserror::Error)]
pub enum ValidateNameError {
    /// The settings file or its naming block is invalid.
    #[error(transparent)]
    Settings(#[from] CheckSettingsError),
    /// Matching `naming.pattern` exhausted the backtracking stack.
    #[error("cannot match naming.pattern {pattern} of {SETTINGS} against the name {name}")]
    Search {
        /// The pattern as abbreviated JSON.
        pattern: String,
        /// The name as abbreviated JSON.
        name: String,
        /// The matching error.
        #[source]
        source: SearchError,
    },
}
