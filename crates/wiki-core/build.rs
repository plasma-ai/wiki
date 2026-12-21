//! Build script: rebuilds the crate when the bundled skills change.

#![forbid(unsafe_code)]

use std::fs;
use std::io;
use std::path::Path;

fn main() -> io::Result<()> {
    const SKILLS: &str = "../../wiki/skills";
    // A branch switch can leave the skills in place without the crate.
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate should sit two levels below the workspace root");
    println!("cargo::rustc-env=SKILL_CHECKOUT_DIR={}", checkout.display());
    // Cargo tracks each embedded file, but not the directory that holds them:
    // without this line a file added there is left out of the next build.
    println!("cargo::rerun-if-changed={SKILLS}");
    // The same holds for the folders the `asset` module embeds.
    println!("cargo::rerun-if-changed=../../wiki/_assets");
    check_skills(Path::new(SKILLS))
}

/// `include_dir` replaces invalid UTF-8 and turns backslashes into slashes.
/// Reject any name that would change before the installer sees it.
fn check_skills(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(io::Error::other(format!(
                "cannot embed a symlink: {path:?}"
            )));
        }
        if entry
            .file_name()
            .to_str()
            .is_none_or(|name| name.contains('\\'))
        {
            return Err(io::Error::other(format!(
                "cannot embed {path:?}: use a UTF-8 name without backslashes"
            )));
        }
        if kind.is_dir() {
            check_skills(&path)?;
        }
    }
    Ok(())
}
