//! Frontmatter writers and repair checks.
//!
//! Each writer returns the new text. Its `_checked` entry also reports
//! whether the edit breaks the original block. For a new page the comparison
//! uses an empty block. The `repaired` entry checks what a planner would write.
//! A missing colon on a key line can raise Python's `IndexError` during
//! either the edit or the check.

use std::any;

use serde_json::Value;
use serde_json::json;
use wiki_format::Frontmatter;
use wiki_format::RepairError;
use wiki_format::RepairOptions;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::format::block;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// Baseline for checking a new page.
const EMPTY: &str = "---\n---";

pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[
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

/// Both reply forms use the same edit or Python exception.
enum Written {
    Block {
        before: Frontmatter,
        after: Frontmatter,
    },
    Raised(ProbeOutcome),
}

impl Written {
    fn text(self) -> ProbeOutcome {
        match self {
            Self::Block { after, .. } => ProbeOutcome::Returned(Value::from(after.as_str())),
            Self::Raised(outcome) => outcome,
        }
    }

    /// Reports whether the edit breaks the original block.
    fn checked(self) -> ProbeOutcome {
        match self {
            Self::Block { before, after } => {
                match wiki_format::repair_breaks_frontmatter(&before, &after) {
                    Ok(breaks) => ProbeOutcome::Returned(json!([after.as_str(), breaks])),
                    Err(RepairError::NoKeyLine(_)) => probe::past_list(),
                }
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
    Ok(Written::Block {
        before: Frontmatter::new(EMPTY),
        after: wiki_format::build_frontmatter(name, created, updated, desc),
    })
}

fn strip_blank_lines(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let after = block.strip_blank_lines();
    Ok(Written::Block {
        before: block,
        after,
    })
}

/// Keeps the request's timestamp for the planner's restamp step.
fn repair<'a>(arguments: &mut Arguments<'a>) -> Result<(Written, &'a str), InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let name = arguments.text("name")?;
    let now = arguments.text("now")?;
    let options = RepairOptions {
        title: arguments.boolean("title")?,
        category: arguments.boolean("category")?,
        order: arguments.boolean("order")?,
    };
    let after = block.repair(name, now, options);
    Ok((written(block, after), now))
}

/// Reports the repaired text, the planner's checks and whether it would repair
/// this block. The planner checks for breakage after restamping. The strict
/// reader compares the original block with the final text after ordering
/// fields and stripping blank lines.
fn repaired(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let (repaired, now) = repair(arguments)?;
    let (before, after) = match repaired {
        Written::Block { before, after } => (before, after),
        Written::Raised(outcome) => return Ok(outcome),
    };
    let checked = after.restamp_updated(now).and_then(|restamped| {
        let breaks = wiki_format::repair_breaks_frontmatter(&before, &restamped)?;
        Ok((restamped, breaks))
    });
    let (restamped, breaks) = match checked {
        Ok(checked) => checked,
        Err(RepairError::NoKeyLine(_)) => return Ok(probe::past_list()),
    };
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
    let after = match arguments.optional_text("title")? {
        Some(title) => block.seed_title(title),
        None => block.seed_title_placeholder(),
    };
    Ok(Written::Block {
        before: block,
        after,
    })
}

fn restamp_updated(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let now = arguments.text("now")?;
    let after = block.restamp_updated(now);
    Ok(written(block, after))
}

fn restamp(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let now = arguments.text("now")?;
    let after = block.restamp(key, now);
    Ok(written(block, after))
}

fn fill_stamp(arguments: &mut Arguments<'_>) -> Result<Written, InvalidRequestError> {
    let block = Frontmatter::new(arguments.text("frontmatter")?);
    let key = arguments.text("key")?;
    let now = arguments.text("now")?;
    let before = arguments.optional_text("before")?;
    let after = block.fill_stamp(key, now, before);
    Ok(written(block, after))
}

/// A missing colon on the key line raises Python's `IndexError`.
fn written(block: Frontmatter, after: Result<Frontmatter, RepairError>) -> Written {
    match after {
        Ok(after) => Written::Block {
            before: block,
            after,
        },
        Err(RepairError::NoKeyLine(_)) => Written::Raised(probe::past_list()),
    }
}
