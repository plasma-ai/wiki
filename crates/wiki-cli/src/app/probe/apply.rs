//! Applying one planned change to a temporary page.
//!
//! The request supplies both the planner's baseline and the bytes on disk
//! at write time. A null value means the file is absent at that step.

use std::any;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;
use wiki_core::RelativePath;
use wiki_core::apply;
use wiki_core::apply::ApplyError;
use wiki_core::apply::WriteOutcome;
use wiki_core::notice::Notice;
use wiki_core::plan::Kept;
use wiki_core::plan::Source;

use crate::app::probe;
use crate::app::probe::ProbeEntry;
use crate::app::probe::ProbeOutcome;
use crate::app::probe::notice;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;
use crate::app::probe::tree;

pub(super) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "apply_plan",
    home: || any::type_name_of_val(&apply::write_file),
    answer: apply_plan,
}];

/// Runs the writer even when the plan would normally omit an unchanged page.
///
/// The reply includes the final text, write status, notices, permission
/// bits and a count of any files left beside the page. A malformed key
/// line during restamping raises `IndexError`. Other write errors are refusals.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe sets up a private fixture before the engine reads it"
)]
fn apply_plan(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let baseline = arguments.optional_text("baseline")?;
    let planned = arguments.text("planned")?;
    let disk = arguments.optional_text("disk")?;
    let now = arguments.text("now")?;
    tree::in_temp(arguments, |folder| {
        let path = folder.join(tree::PAGE);
        if let Some(disk) = disk {
            fs::write(&path, disk).map_err(InvalidRequestError::Unbuilt)?;
        }
        let source = Source {
            text: baseline.map(str::to_owned),
            crlf: false,
        };
        let kept = Kept::admit(source, planned.to_owned(), true)
            .expect("a plan should keep every file git lists");
        let relative =
            RelativePath::new(tree::PAGE).expect("the page's name should be a path below a root");
        let outcome = match apply::write_file(folder, &relative, &kept, now, arguments.context) {
            Ok(outcome) => outcome,
            Err(ApplyError::Stamp(_)) => return Ok(probe::past_list()),
            Err(error) => return Ok(ProbeOutcome::Refused(probe::chain(&error))),
        };
        let notices = match outcome {
            WriteOutcome::Skipped => notice::described(&[Notice::WriteSkip {
                path: tree::PAGE.to_owned(),
            }]),
            WriteOutcome::Unchanged | WriteOutcome::Dropped | WriteOutcome::Written => Vec::new(),
        };
        let (held, mode) = if path.exists() {
            let bytes = fs::read(&path).map_err(InvalidRequestError::Unbuilt)?;
            let text = String::from_utf8(bytes).expect("the probe and the writer both write UTF-8");
            let metadata = fs::metadata(&path).map_err(InvalidRequestError::Unbuilt)?;
            (Some(text), Some(metadata.permissions().mode() & 0o777))
        } else {
            (None, None)
        };
        let mut beside = 0_usize;
        for entry in fs::read_dir(folder).map_err(InvalidRequestError::Unbuilt)? {
            if entry.map_err(InvalidRequestError::Unbuilt)?.file_name() != tree::PAGE {
                beside += 1;
            }
        }
        let written = matches!(outcome, WriteOutcome::Written);
        Ok(ProbeOutcome::Returned(json!([
            held, written, notices, mode, beside
        ])))
    })
}
