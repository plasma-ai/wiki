//! YAML 1.1 tag resolution for plain scalars. Keep the source text even
//! when another reader would interpret it as a number, boolean or date.

use wiki_pytext::re::Pattern;

use crate::patterns;

/// The implicit tag of a YAML scalar.
///
/// The loader tries eight implicit resolvers in order. Unmatched scalars
/// fall back to strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScalarTag {
    /// A boolean, `tag:yaml.org,2002:bool`.
    Bool,
    /// A float, `tag:yaml.org,2002:float`.
    Float,
    /// An integer, `tag:yaml.org,2002:int`.
    Int,
    /// The merge key `<<`, `tag:yaml.org,2002:merge`.
    Merge,
    /// A null, `tag:yaml.org,2002:null`.
    Null,
    /// A date, or a date and a time, `tag:yaml.org,2002:timestamp`.
    Timestamp,
    /// The value key `=`, `tag:yaml.org,2002:value`.
    Value,
    /// A key of YAML itself, `tag:yaml.org,2002:yaml`. No plain scalar opens
    /// with `!`, `&` or `*`, so only a quoted scalar under the non-specific
    /// tag `!` resolves to it.
    Yaml,
    /// A string, `tag:yaml.org,2002:str`.
    Str,
}

impl ScalarTag {
    /// Resolves a plain scalar or a scalar with the non-specific tag `!`.
    ///
    /// Untagged quoted scalars are strings. Explicit tags other than `!`
    /// bypass resolution. For an implicit tag the first character selects
    /// candidate patterns in loader order, and the first match wins.
    ///
    /// Each pattern ends in `$`, so a single final newline still matches.
    /// For example, a block scalar `! |` containing `12` resolves to an integer.
    pub fn resolve(value: &str) -> Self {
        // No resolver matches an internal newline. Reject it before sending
        // an unbounded block scalar to the bounded backtracking engine.
        if value.strip_suffix('\n').unwrap_or(value).contains('\n') {
            return Self::Str;
        }
        let resolvers: &[Self] = match value.chars().next() {
            None | Some('~') => &[Self::Null],
            Some('y' | 'Y' | 't' | 'T' | 'f' | 'F' | 'o' | 'O') => &[Self::Bool],
            Some('n' | 'N') => &[Self::Bool, Self::Null],
            Some('-' | '+') => &[Self::Float, Self::Int],
            Some('0'..='9') => &[Self::Float, Self::Int, Self::Timestamp],
            Some('.') => &[Self::Float],
            Some('<') => &[Self::Merge],
            Some('=') => &[Self::Value],
            Some('!' | '&' | '*') => &[Self::Yaml],
            Some(_) => &[],
        };
        resolvers
            .iter()
            .copied()
            .find(|tag| {
                tag.pattern()
                    .is_some_and(|pattern| pattern.match_start(value).is_some())
            })
            .unwrap_or(Self::Str)
    }

    /// Returns the tag in YAML's spelling, such as `tag:yaml.org,2002:str`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "tag:yaml.org,2002:bool",
            Self::Float => "tag:yaml.org,2002:float",
            Self::Int => "tag:yaml.org,2002:int",
            Self::Merge => "tag:yaml.org,2002:merge",
            Self::Null => "tag:yaml.org,2002:null",
            Self::Timestamp => "tag:yaml.org,2002:timestamp",
            Self::Value => "tag:yaml.org,2002:value",
            Self::Yaml => "tag:yaml.org,2002:yaml",
            Self::Str => "tag:yaml.org,2002:str",
        }
    }

    /// Strings are the fallback and have no resolver pattern.
    fn pattern(self) -> Option<&'static Pattern> {
        let pattern = match self {
            Self::Bool => &patterns::IMPLICIT_BOOL,
            Self::Float => &patterns::IMPLICIT_FLOAT,
            Self::Int => &patterns::IMPLICIT_INT,
            Self::Merge => &patterns::IMPLICIT_MERGE,
            Self::Null => &patterns::IMPLICIT_NULL,
            Self::Timestamp => &patterns::IMPLICIT_TIMESTAMP,
            Self::Value => &patterns::IMPLICIT_VALUE,
            Self::Yaml => &patterns::IMPLICIT_YAML,
            Self::Str => return None,
        };
        Some(pattern)
    }
}
