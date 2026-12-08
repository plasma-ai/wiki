//! The write of one file of a plan, under the name the reference side's
//! names state.
//!
//! The file is `page.md` at the root of a wiki of its own, which is removed
//! once the file is written. It holds the text a request gives as its bytes,
//! carriage returns and all, when the writer comes to it, or is not there.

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
use crate::app::probe::pytext::path as tree;
use crate::app::probe::request::Arguments;
use crate::app::probe::request::InvalidRequestError;

/// The name of the file a request writes, below the wiki's root.
const PAGE: &str = "page.md";

/// The entries, in the order of the reference side's names.
pub(in crate::app::probe) const ENTRIES: &[ProbeEntry] = &[ProbeEntry {
    name: "apply_plan",
    home: || any::type_name_of_val(&apply::write_file),
    answer: apply_plan,
}];

/// Answers what the writer makes of one file whose plan read `baseline`,
/// `None` for a file that was not there, and planned `planned`, where the
/// file holds `disk` when the writer comes to it, `None` for no file, under
/// the stamp `now`.
///
/// The answer lists the text the file then holds, or `None` where there is
/// no file; whether it was written; each notice as its kind and its line;
/// the permission bits of the file, or `None`; and how many names its
/// folder holds beside it, a temporary file a write left among them. A
/// restamp that meets a field whose first line holds no colon raises v1's
/// `IndexError`, and any other failure of the write is a refusal: the
/// file is one the writer can always read and write.
///
/// The file is handed to the writer whatever its texts, as v1's writer is
/// handed every file of its plan: the engine's plan hands it only a file it
/// changes.
#[expect(
    clippy::disallowed_methods,
    reason = "the probe writes a file of a tree of its own, and reads back what the write left"
)]
fn apply_plan(arguments: &mut Arguments<'_>) -> Result<ProbeOutcome, InvalidRequestError> {
    let baseline = arguments.optional_text("baseline")?;
    let planned = arguments.text("planned")?;
    let disk = arguments.optional_text("disk")?;
    let now = arguments.text("now")?;
    let context = arguments.context();
    let folder = tree::fresh(arguments.temp()).map_err(InvalidRequestError::Unbuilt)?;
    let outcome = (|| {
        let path = folder.join(PAGE);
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
            RelativePath::new(PAGE).expect("the page's name should be a path below a root");
        let outcome = match apply::write_file(&folder, &relative, &kept, now, context) {
            Ok(outcome) => outcome,
            Err(ApplyError::Stamp(_)) => return Ok(probe::past_list()),
            Err(error) => return Ok(ProbeOutcome::Refused(probe::chain(&error))),
        };
        let notices = match outcome {
            WriteOutcome::Skipped => {
                let notice = Notice::WriteSkip {
                    path: PAGE.to_owned(),
                };
                vec![json!([notice.kind(), notice.description()])]
            }
            WriteOutcome::Unchanged | WriteOutcome::Dropped | WriteOutcome::Written => Vec::new(),
        };
        // The file is a plain file or nothing, and any text the probe or
        // the writer puts there is UTF-8.
        let held = path
            .exists()
            .then(|| fs::read(&path))
            .transpose()
            .map_err(InvalidRequestError::Unbuilt)?
            .map(|bytes| String::from_utf8(bytes).expect("the file should hold UTF-8"));
        let mode = held
            .is_some()
            .then(|| fs::metadata(&path))
            .transpose()
            .map_err(InvalidRequestError::Unbuilt)?
            .map(|metadata| metadata.permissions().mode() & 0o777);
        let entries = fs::read_dir(&folder)
            .map_err(InvalidRequestError::Unbuilt)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(InvalidRequestError::Unbuilt)?;
        let beside = entries
            .iter()
            .filter(|entry| entry.file_name() != PAGE)
            .count();
        let written = matches!(outcome, WriteOutcome::Written);
        Ok(ProbeOutcome::Returned(json!([
            held, written, notices, mode, beside
        ])))
    })();
    let removed = fs::remove_dir_all(&folder);
    let outcome = outcome?;
    removed.map_err(InvalidRequestError::Unbuilt)?;
    Ok(outcome)
}
