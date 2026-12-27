//! Fixtures and JSON results shared across retrieval workflows.

use std::fs;

use serde_json::Value;

use crate::support::Sandbox;
use crate::support::TestResult;

/// The documented passage index and snapshot names, for file safety tests.
pub(crate) const PASSAGE_INDEX: &str = "retrieval.v9.db";

pub(crate) fn snapshot_file(id: &str) -> String {
    format!("{id}.v9.db")
}

/// Creates a declared wiki containing the given pages.
pub(crate) fn wiki(pages: &[(&str, &str)]) -> TestResult<Sandbox> {
    let sandbox = Sandbox::wiki()?;
    for (name, text) in pages {
        let path = sandbox.work().join(name);
        fs::create_dir_all(path.parent().expect("page directory"))?;
        fs::write(path, text)?;
    }
    Ok(sandbox)
}

/// Reads one successful command's JSON document.
pub(crate) fn document(sandbox: &Sandbox, args: &[&str]) -> TestResult<Value> {
    let mut command = sandbox.command(args);
    command.arg("--json");
    let output = sandbox.observe(command)?;
    assert!(output.status.success(), "{args:?}: {output}");
    assert_eq!(output.stderr, "", "{args:?}");
    Ok(serde_json::from_str(&output.stdout)?)
}

/// Returns the result paths in display order.
pub(crate) fn paths(document: &Value) -> Vec<&str> {
    document["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|hit| hit["path"].as_str().expect("path"))
        .collect()
}
