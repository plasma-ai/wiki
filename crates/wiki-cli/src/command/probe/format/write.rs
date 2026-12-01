//! The writers of a frontmatter block, each function under the name its row
//! of `parity/format_map.toml` states, and each again under that name with
//! `_checked` after it; and the repair of a block as a planner checks and
//! writes it, under `repaired`.
//!
//! An answer under a writer's own name is the text of the block it writes.
//! An answer under the second name is a list of that text and whether the
//! block written breaks the block the writer was given, as
//! `repair_breaks_frontmatter` answers it; the block of a new page is
//! checked against the empty block, of a page that has none. So a write that
//! breaks a block shows in the verdict as well as in the text. Where v1
//! splits a key line that holds no colon past its end, which no caller of
//! v1's meets, the answer is the `IndexError` v1 raises, and the engine's
//! function is not called, but for the repair, which meets such a key line
//! only after edits of its own and errs where v1 raises.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;
use wiki_format::RepairError;
use wiki_format::RepairOptions;

use crate::command::probe::ProbeEntry;
use crate::command::probe::ProbeOutcome;
use crate::command::probe::format::block;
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
        name: "strip_blank_lines",
        home: || any::type_name_of_val(&Frontmatter::strip_blank_lines),
        answer: |arguments| Ok(strip_blank_lines(arguments)?.text()),
    },
    ProbeEntry {
        name: "strip_blank_lines_checked",
        home: || any::type_name_of_val(&Frontmatter::strip_blank_lines),
        answer: |arguments| Ok(strip_blank_lines(arguments)?.checked()),
    },
    ProbeEntry {
        name: "repair_frontmatter",
        home: || any::type_name_of_val(&Frontmatter::repair),
        answer: |arguments| Ok(repair(arguments)?.0.text()),
    },
    ProbeEntry {
        name: "repair_frontmatter_checked",
        home: || any::type_name_of_val(&Frontmatter::repair),
        answer: |arguments| Ok(repair(arguments)?.0.checked()),
    },
    ProbeEntry {
        name: "repaired",
        home: || any::type_name_of_val(&Frontmatter::repair),
        answer: repaired,
    },
    ProbeEntry {
        name: "order_frontmatter",
        home: || any::type_name_of_val(&Frontmatter::order),
        answer: |arguments| Ok(order(arguments)?.text()),
    },
    ProbeEntry {
        name: "order_frontmatter_checked",
        home: || any::type_name_of_val(&Frontmatter::order),
        answer: |arguments| Ok(order(arguments)?.checked()),
    },
    ProbeEntry {
        name: "seed_frontmatter_title",
        home: || any::type_name_of_val(&Frontmatter::seed_title),
        answer: |arguments| Ok(seed_title(arguments)?.text()),
    },
    ProbeEntry {
        name: "seed_frontmatter_title_checked",
        home: || any::type_name_of_val(&Frontmatter::seed_title),
        answer: |arguments| Ok(seed_title(arguments)?.checked()),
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

fn strip_blank_lines(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let after = block.strip_blank_lines();
    Ok(Written::Block {
        before: block,
        after,
    })
}

/// Returns what the repair wrote of the block of a request, and the stamp
/// of the request.
fn repair<'a>(arguments: &mut Arguments<'a>) -> Result<(Written, &'a str), InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let name = arguments.text("name")?;
    let now = arguments.text("now")?;
    let options = RepairOptions {
        title: arguments.boolean("title")?,
        category: arguments.boolean("category")?,
        order: arguments.boolean("order")?,
    };
    let written = match block.repair(name, now, options) {
        Ok(after) => Written::Block {
            before: block,
            after,
        },
        Err(RepairError::Construct(error)) => Written::Raised(scalar::raised(error)),
        Err(RepairError::NoKeyLine(_)) => Written::Raised(past_list()),
    };
    Ok((written, now))
}

/// Answers the repair of a block as a planner checks and writes it: the
/// block repaired, whether the check of the repair holds, as the planner
/// puts it to the block repaired and restamped with the stamp of the
/// request, the findings of a strict reader on the block given and on the
/// block a write makes of the repaired one, restamped, ordered and rid of
/// stray blank lines, and whether a planner repairs the block given: one
/// that is not empty, that is the whole block v1 cuts from its lines, and
/// that is neither valid YAML that is no mapping nor a mapping no writer
/// can address.
fn repaired(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let (repaired, now) = repair(arguments)?;
    let (before, after) = match repaired {
        Written::Block { before, after } => (before, after),
        Written::Raised(outcome) => return Ok(outcome),
    };
    if splits_its_key_line(&after, "updated") {
        return Ok(past_list());
    }
    let restamped = match after.restamp_updated(now) {
        Ok(restamped) => restamped,
        Err(error) => return Ok(scalar::raised(error)),
    };
    if span::splits_past_a_key_line(&before, &restamped) {
        return Ok(past_list());
    }
    let breaks = wiki_format::repair_breaks_frontmatter(&before, &restamped);
    let written = restamped.order().strip_blank_lines();
    let issues =
        |block: &Frontmatter| -> Value { block.issues().iter().map(block::issue).collect() };
    let lines: Vec<&str> = before.as_str().split('\n').collect();
    let whole = wiki_format::extract_frontmatter(&lines).is_some_and(|(cut, _)| cut == before);
    let planned = whole && !before.is_nonmapping() && !before.is_unaddressable();
    Ok(ProbeOutcome::Returned(json!([
        after.as_str(),
        breaks,
        issues(&before),
        issues(&written),
        planned,
    ])))
}

fn order(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let after = block.order();
    Ok(Written::Block {
        before: block,
        after,
    })
}

/// Seeds the title of a request, or the placeholder where it gives none.
fn seed_title(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let seeded = match arguments.optional_text("title")? {
        Some(title) => block.seed_title(title),
        None => Ok(block.seed_title_placeholder()),
    };
    Ok(written(block, seeded))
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
/// with no closing fence spans no line, and no caller of v1's writes into
/// such a block. In a closed block whose body opens with a line of two
/// byte order marks or more, the reader names each key line at the line
/// above it, and a planner restamps such a block once it has repaired it.
fn splits_its_key_line(block: &Frontmatter, key: &str) -> bool {
    block
        .field_text(key)
        .is_some_and(|field| !field.split('\n').next().unwrap_or_default().contains(':'))
}
