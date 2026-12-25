//! Frontmatter repair and the fields a page or index contributes to its parent.

use std::borrow::Cow;

use wiki_format::Frontmatter;
use wiki_format::RepairError;
use wiki_format::RepairOptions;

use crate::notice::Notice;
use crate::plan::ChildFields;
use crate::plan::PlanPageError;
use crate::plan::ReadChildError;
use crate::relative::RelativePath;

const NONMAPPING: &str = "not a key: value mapping";
pub(crate) const UNADDRESSABLE: &str = "keys are not column-0 key: value lines";
pub(crate) const UNREPAIRABLE: &str = "its repair would break the YAML";
pub(crate) const STAMP_ALIAS: &str = "a display field aliases updated";

/// A refusal leaves the whole file untouched and reports the reason.
pub(super) enum Repair {
    Refused(&'static str),
    Ready(BlockPlan),
}

/// The proposed block and the one used to read headings and parent rows.
pub(super) struct BlockPlan {
    pub(super) frontmatter: Frontmatter,
    /// A page needs its heading immediately. An index reports a failure
    /// here only after checking the rows it will prune.
    pub(super) written: Result<Frontmatter, PlanPageError>,
}

pub(super) fn repair(
    read: &Frontmatter,
    name: &str,
    now: &str,
    titles_required: bool,
) -> Result<Repair, RepairError> {
    if read.is_nonmapping() {
        return Ok(Repair::Refused(NONMAPPING));
    }
    if read.is_unaddressable() {
        return Ok(Repair::Refused(UNADDRESSABLE));
    }
    let options = RepairOptions {
        title: true,
        category: true,
        order: true,
    };
    let repaired = read.repair(name, now, options)?;
    let restamped = repaired.restamp_updated(now)?;
    if wiki_format::repair_breaks_frontmatter(read, &restamped)? {
        return Ok(Repair::Refused(UNREPAIRABLE));
    }
    // A display field that follows the stamp could change the heading or
    // the parent row on every run. Custom fields may still follow the stamp.
    if read.block().aliased
        && ["title", "desc", "category"]
            .iter()
            .any(|key| repaired.block().field(key) != restamped.block().field(key))
    {
        return Ok(Repair::Refused(STAMP_ALIAS));
    }
    let plan = finish(Some(read), repaired, Some(restamped), now, titles_required);
    Ok(Repair::Ready(plan))
}

pub(super) fn malformed(path: &RelativePath, reason: &str) -> Notice {
    Notice::FrontmatterMalformed {
        path: path.as_str().to_owned(),
        reason: reason.to_owned(),
    }
}

pub(super) fn fresh(
    name: &str,
    title: Option<&str>,
    now: &str,
    titles_required: bool,
) -> BlockPlan {
    let mut frontmatter = wiki_format::build_frontmatter(name, now, now, wiki_format::PLACEHOLDER);
    if let Some(title) = title {
        frontmatter = frontmatter.seed_title(title);
    }
    finish(None, frontmatter, None, now, titles_required)
}

fn finish(
    read: Option<&Frontmatter>,
    mut frontmatter: Frontmatter,
    mut restamped: Option<Frontmatter>,
    now: &str,
    titles_required: bool,
) -> BlockPlan {
    if titles_required {
        // Repair removes an unset title. If seeding it restores the original
        // block, reuse its parsed YAML. Seeding can also disturb field order.
        let seeded = frontmatter.seed_title_placeholder();
        let seeded = match read {
            Some(read) if *read == seeded => read.clone(),
            _ => seeded,
        };
        let seeded = seeded.order().strip_blank_lines();
        if seeded != frontmatter {
            frontmatter = seeded;
            restamped = None;
        }
    }
    let written = as_written(&frontmatter, restamped, now).map_err(PlanPageError::from);
    BlockPlan {
        frontmatter,
        written,
    }
}

/// Keeps the proposed block if the strict reader rejects the stamp.
fn as_written(
    frontmatter: &Frontmatter,
    restamped: Option<Frontmatter>,
    now: &str,
) -> Result<Frontmatter, RepairError> {
    let restamped = match restamped {
        Some(restamped) => restamped,
        None => frontmatter.restamp_updated(now)?,
    };
    if restamped.issues().is_empty() {
        Ok(restamped)
    } else {
        Ok(frontmatter.clone())
    }
}

/// Reads the fields for a parent row and retains any errors until that
/// parent actually needs the field. A skipped file supplies its original
/// block for both views so aliases keep their stored values.
pub(super) fn child_fields(
    text: &str,
    planned: Option<&Frontmatter>,
    written: Option<&Frontmatter>,
    now: &str,
) -> ChildFields {
    let (Some((cut, _)), _) = wiki_format::split_page(text) else {
        return ChildFields {
            category: Ok(String::new()),
            desc: Ok(None),
            planned_desc: Ok(None),
        };
    };
    // A repair can introduce a closing fence inside the planned block.
    // Reuse the parsed blocks only when a reader sees the same boundaries.
    let (block, written) = match planned {
        Some(planned) if planned.as_str() == cut => (planned.clone(), written.cloned()),
        _ => (Frontmatter::new(cut), None),
    };
    let written = match written {
        Some(written) => Ok(written),
        None => as_written(&block, None, now),
    };
    let description = |block: &Frontmatter| block.desc().map(|desc| desc.map(Cow::into_owned));
    let (category, desc) = match written {
        Ok(written) => (
            written.category().map_err(ReadChildError::from),
            description(&written).map_err(ReadChildError::from),
        ),
        Err(error) => (Err(error.clone().into()), Err(error.into())),
    };
    ChildFields {
        category,
        desc,
        planned_desc: description(&block),
    }
}
