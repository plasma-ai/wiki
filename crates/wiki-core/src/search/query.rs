//! FTS5 expressions shared by page and passage searches.

use std::collections::BTreeSet;

use rusqlite::Connection;
use rusqlite::ffi::SQLITE_ERROR;
use rusqlite::types::Value;
use wiki_pytext::text;

use crate::relative::RelativePath;
use crate::search::Query;
use crate::search::QueryMode;
use crate::search::SearchError;
use crate::search::schema::CREATE_TABLES;

/// Raw expressions can name columns. Validate passage queries against
/// the passage columns, which differ from the page columns.
const PASSAGE_PROBE: &str =
    "CREATE VIRTUAL TABLE notes_fts USING fts5(title, heading, tags, body, desc)";

/// Sorted for binary search. Negations and temporal prepositions carry
/// meaning even in a relaxed query.
const OR_STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "been", "being", "by", "can", "could", "did", "do",
    "does", "for", "from", "had", "has", "have", "he", "her", "him", "his", "how", "i", "if", "in",
    "into", "is", "it", "its", "me", "my", "of", "on", "or", "our", "she", "should", "so", "that",
    "the", "their", "them", "then", "there", "these", "they", "this", "to", "us", "was", "we",
    "were", "what", "when", "where", "which", "who", "why", "will", "with", "would", "you", "your",
];

/// Primary and optional fallback FTS5 query expressions for a [`QueryMode`].
pub(crate) struct MatchPlan {
    /// Primary FTS5 expression.
    pub(crate) primary: String,
    /// Mode label for `primary`.
    pub(crate) primary_mode: QueryMode,
    /// Optional fallback OR expression (populated only for [`QueryMode::Relaxed`]).
    pub(crate) fallback: Option<String>,
    /// Disjuncts used to score coverage, without the tag filter.
    pub(super) any_terms: Vec<String>,
}

impl MatchPlan {
    /// Only page queries wrap the expression in a tag filter. Passage
    /// searches check the tag separately on the containing page.
    pub(crate) fn new(query: &Query<'_>, mode: QueryMode) -> Result<Self, SearchError> {
        if text::strip(query.text).is_empty() {
            return Err(SearchError::EmptyQuery);
        }
        let mode = if query.raw { QueryMode::All } else { mode };
        let any_terms = if mode == QueryMode::All {
            Vec::new()
        } else {
            any_terms(query)?
        };
        let tagged = |expression: String| match query.tag {
            Some(tag) => format!("({expression}) AND tags:{}", quoted(tag)),
            None => expression,
        };
        let disjunction = || {
            // An empty phrase matches nothing. An empty expression is a syntax error.
            tagged(if any_terms.is_empty() {
                quoted("")
            } else {
                any_terms.join(" OR ")
            })
        };
        let (primary, primary_mode) = match mode {
            QueryMode::Any => (disjunction(), QueryMode::Any),
            QueryMode::All | QueryMode::Relaxed => {
                (tagged(strict_expression(query)?), QueryMode::All)
            }
        };
        let fallback = (mode == QueryMode::Relaxed)
            .then(disjunction)
            .filter(|expression| expression != &primary);
        Ok(Self {
            primary,
            primary_mode,
            fallback,
            any_terms,
        })
    }

    /// Retries only when the strict expression ran successfully and found no rows.
    pub(super) fn execute<T>(
        &self,
        mut select: impl FnMut(&str, QueryMode) -> Result<Vec<T>, SearchError>,
    ) -> Result<Vec<T>, SearchError> {
        let rows = select(&self.primary, self.primary_mode)?;
        if rows.is_empty()
            && let Some(fallback) = &self.fallback
        {
            return select(fallback, QueryMode::Any);
        }
        Ok(rows)
    }
}

/// Quotes a literal term for FTS5.
pub(crate) fn quoted(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

/// Quotes literal terms so FTS5 never treats a word as an operator.
fn strict_expression(query: &Query<'_>) -> Result<String, SearchError> {
    if query.raw {
        let expression = text::strip(query.text);
        // Check the raw expression on its own. Wrapping `a) OR (b` would
        // balance its parentheses and leave `a` outside the tag filter.
        if query.tag.is_some() {
            check_expression(expression, CREATE_TABLES)?;
        }
        return Ok(expression.to_owned());
    }

    // A starred last term is wider than its unstarred twin. Keep both.
    let mut terms = text::split(query.text).peekable();
    let mut seen = BTreeSet::new();
    let mut expressions = Vec::new();
    while let Some(term) = terms.next() {
        if query.prefix && terms.peek().is_none() {
            expressions.push(quoted(term) + "*");
        } else if seen.insert(term) {
            expressions.push(quoted(term));
        }
    }
    Ok(expressions.join(" "))
}

/// Each disjunct is also a term to check for coverage, without the tag filter.
fn any_terms(query: &Query<'_>) -> rusqlite::Result<Vec<String>> {
    let mut terms = text::split(query.text).peekable();
    // An ASCII letter or digit always makes a token. For other terms let
    // unicode61 decide by matching the term against the query itself.
    let probe;
    let mut tokenized = if query.text.is_ascii() {
        None
    } else {
        probe = Connection::open_in_memory()?;
        probe.execute_batch(CREATE_TABLES)?;
        probe.execute("INSERT INTO notes_fts(body) VALUES (?)", [query.text])?;
        Some(probe.prepare("SELECT EXISTS(SELECT 1 FROM notes_fts WHERE notes_fts MATCH ?)")?)
    };

    // Drop stopwords only if at least one content term survives. The
    // starred final term always counts as content, even when repeated.
    let mut seen = BTreeSet::new();
    let mut content = Vec::new();
    let mut stopwords = Vec::new();
    while let Some(term) = terms.next() {
        let prefix = query.prefix && terms.peek().is_none();
        let lower = text::lower(term);
        let stopword = !prefix && is_stopword(&lower);
        if !prefix && !seen.insert(lower) {
            continue;
        }
        let expression = quoted(term);
        let has_tokens = match &mut tokenized {
            Some(statement) => statement.query_row([&expression], |row| row.get(0))?,
            None => term.bytes().any(|b| b.is_ascii_alphanumeric()),
        };
        if !has_tokens {
            continue;
        }
        if prefix {
            content.push(expression + "*");
        } else if stopword {
            stopwords.push(expression);
        } else {
            content.push(expression);
        }
    }
    Ok(if content.is_empty() {
        stopwords
    } else {
        content
    })
}

/// Strips surrounding punctuation only for this check. Phrases such as
/// "what-if" still reach FTS5 intact.
fn is_stopword(lower: &str) -> bool {
    let word = lower.trim_matches(|ch: char| {
        ch.is_ascii() && !ch.is_ascii_alphanumeric()
            || matches!(ch, '\u{00ab}' | '\u{00bb}' | '\u{2018}'..='\u{201f}')
    });
    OR_STOPWORDS.binary_search(&word).is_ok()
}

/// Appends the optional folder-prefix scope predicate to a SQL query.
pub(crate) fn append_scope_filter(
    sql: &mut String,
    parameters: &mut Vec<Value>,
    scope: &RelativePath,
) {
    if !scope.is_root() {
        let folder = scope.as_str();
        let prefix = format!("{folder}/");
        sql.push_str(" AND (folder = ? OR substr(folder, 1, ?) = ?)");
        let length = i64::try_from(text::len(&prefix))
            .expect("the length of a folder's path should fit an i64");
        parameters.extend([
            Value::Text(folder.to_owned()),
            Value::Integer(length),
            Value::Text(prefix),
        ]);
    }
}

/// Checks a failed passage query against its own set of searchable columns.
pub(crate) fn map_passage_query_error<T>(
    result: rusqlite::Result<T>,
    expression: &str,
) -> Result<T, SearchError> {
    map_fts_query_error(result, expression, PASSAGE_PROBE)
}

/// SQLite also reports a broken index as SQLITE_ERROR. Blame the
/// expression only when FTS5 rejects it on a fresh index too.
pub(super) fn map_fts_query_error<T>(
    result: rusqlite::Result<T>,
    expression: &str,
    schema: &str,
) -> Result<T, SearchError> {
    result.or_else(|error| {
        if error.sqlite_extended_error_code() == Some(SQLITE_ERROR) {
            check_expression(expression, schema)?;
        }
        Err(SearchError::Index(error))
    })
}

/// Checks the syntax against the same columns in an empty index, so FTS5
/// parses the expression without searching the wiki again.
pub(super) fn check_expression(expression: &str, schema: &str) -> Result<(), SearchError> {
    let probe = Connection::open_in_memory()?;
    probe.execute_batch(schema)?;
    match probe.query_row(
        "SELECT EXISTS(SELECT 1 FROM notes_fts WHERE notes_fts MATCH ?)",
        (expression,),
        |_| Ok(()),
    ) {
        Err(rusqlite::Error::SqliteFailure(failure, message))
            if failure.extended_code == SQLITE_ERROR =>
        {
            Err(SearchError::InvalidQuery {
                expression: expression.to_owned(),
                message: message.unwrap_or_else(|| failure.to_string()),
            })
        }
        result => result.map_err(SearchError::Index),
    }
}
