//! Support shared by this crate's integration tests.

use wiki_format::BlockIssue;
use wiki_format::IssueCause;

/// The result a fallible test returns.
pub(crate) type TestResult<T = ()> = anyhow::Result<T>;

/// A finding on a line of the original page.
pub(crate) fn issue(line: usize, cause: IssueCause, reason: &str) -> BlockIssue {
    BlockIssue {
        line,
        cause,
        reason: reason.to_owned(),
    }
}
