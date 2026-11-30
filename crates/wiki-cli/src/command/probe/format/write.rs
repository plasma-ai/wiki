//! The writers of a frontmatter block, each function under the name its row
//! of `parity/format_map.toml` states, and each again under that name with
//! `_checked` after it.
//!
//! An answer under a writer's own name is the text of the block it writes.
//! An answer under the second name is a list of that text and whether the
//! block written breaks the block the writer was given, as
//! `repair_breaks_frontmatter` answers it; the block of a new page is
//! checked against the empty block, of a page that has none. So a write that
//! breaks a block shows in the verdict as well as in the text. Where v1
//! splits a key line that holds no colon past its end, which no caller of
//! v1's meets, the answer is the `IndexError` v1 raises, and the engine's
//! function is not called.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::format::scalar;
use crate::command::probe::format::span;
use crate::command::probe::past_list;
use crate::command::probe::request::Arguments;
use crate::command::probe::request::InvalidRequestError;

/// The block a new page's block is checked against: the empty one, of a
/// page that has none.
const EMPTY: &str = "---\n---";

/// The entries, in the order of the format map, each followed by its
/// checked form.
pub(in crate::command::probe) const ENTRIES: &[ProbeEntry] = &[
    ProbeEntry {
        name: "build_frontmatter",
        home: || any::type_name_of_val(&wiki_format::build_frontmatter),
        answer: |arguments| Ok(build_frontmatter(arguments)?.text()),
    },
    ProbeEntry {
        name: "build_frontmatter_checked",
        home: || any::type_name_of_val(&wiki_format::build_frontmatter),
        answer: |arguments| Ok(build_frontmatter(arguments)?.checked()),
    },
    ProbeEntry {
        name: "restamp_updated",
        home: || any::type_name_of_val(&Frontmatter::restamp_updated),
        answer: |arguments| Ok(restamp_updated(arguments)?.text()),
    },
    ProbeEntry {
        name: "restamp_updated_checked",
        home: || any::type_name_of_val(&Frontmatter::restamp_updated),
        answer: |arguments| Ok(restamp_updated(arguments)?.checked()),
    },
    ProbeEntry {
        name: "restamp",
        home: || any::type_name_of_val(&Frontmatter::restamp),
        answer: |arguments| Ok(restamp(arguments)?.text()),
    },
    ProbeEntry {
        name: "restamp_checked",
        home: || any::type_name_of_val(&Frontmatter::restamp),
        answer: |arguments| Ok(restamp(arguments)?.checked()),
    },
    ProbeEntry {
        name: "_fill_stamp",
        home: || any::type_name_of_val(&Frontmatter::fill_stamp),
        answer: |arguments| Ok(fill_stamp(arguments)?.text()),
    },
    ProbeEntry {
        name: "_fill_stamp_checked",
        home: || any::type_name_of_val(&Frontmatter::fill_stamp),
        answer: |arguments| Ok(fill_stamp(arguments)?.checked()),
    },
];

/// What a writer did with the arguments of one request.
enum Written {
    /// The writer wrote `after` of the block `before`.
    Block {
        /// The block the writer was given.
        before: Frontmatter,
        /// The block it wrote.
        after: Frontmatter,
    },
    /// v1 raises, where the writer errs or is not called.
    Raised(ProbeOutcome),
}

impl Written {
    /// Answers the text of the block written.
    fn text(self) -> ProbeOutcome {
        match self {
            Self::Block { after, .. } => ProbeOutcome::Returned(Value::from(after.as_str())),
            Self::Raised(outcome) => outcome,
        }
    }

    /// Answers the text of the block written and whether it breaks the
    /// block the writer was given, or the `IndexError` v1's check raises.
    fn checked(self) -> ProbeOutcome {
        match self {
            Self::Block { before, after } => {
                if span::splits_past_a_key_line(&before, &after) {
                    return past_list();
                }
                let breaks = wiki_format::repair_breaks_frontmatter(&before, &after);
                ProbeOutcome::Returned(json!([after.as_str(), breaks]))
            }
            Self::Raised(outcome) => outcome,
        }
    }
}

fn build_frontmatter(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let name = arguments.text("name")?;
    let created = arguments.text("created")?;
    let updated = arguments.text("updated")?;
    let desc = arguments.text("desc")?;
    let built = wiki_format::build_frontmatter(name, created, updated, desc);
    Ok(written(Frontmatter::new(EMPTY), built))
}

fn restamp_updated(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let now = arguments.text("now")?;
    if splits_its_key_line(&block, "updated") {
        return Ok(Written::Raised(past_list()));
    }
    let restamped = block.restamp_updated(now);
    Ok(written(block, restamped))
}

fn restamp(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let now = arguments.text("now")?;
    if splits_its_key_line(&block, key) {
        return Ok(Written::Raised(past_list()));
    }
    let restamped = block.restamp(key, now);
    Ok(written(block, restamped))
}

fn fill_stamp(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let now = arguments.text("now")?;
    let before = arguments.optional_text("before")?;
    if splits_its_key_line(&block, key) {
        return Ok(Written::Raised(past_list()));
    }
    let filled = block.fill_stamp(key, now, before);
    Ok(written(block, filled))
}

/// Returns what a writer did, from the block it was given and what it
/// returned.
fn written(
    before: Frontmatter,
    after: Result<Frontmatter, wiki_format::ConstructError>,
) -> Written {
    match after {
        Ok(after) => Written::Block { before, after },
        Err(error) => Written::Raised(scalar::raised(error)),
    }
}

/// Returns whether v1 splits the key line of the field of `key` past its
/// end: where the block holds such a field, and its first line holds no
/// colon.
///
/// The field of a key a strict reader composes on the last line of a block
/// with no closing fence spans no line. No caller of v1's writes into such
/// a block.
fn splits_its_key_line(block: &Frontmatter, key: &str) -> bool {
    block
        .field_text(key)
        .is_some_and(|field| !field.split('\n').next().unwrap_or_default().contains(':'))
}
