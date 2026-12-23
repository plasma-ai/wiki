//! The git merge driver, v1's `_merge` command and the steps it calls.
//!
//! `init` and `config` register a driver that runs `wiki _merge %O %A %B %L
//! %P`, and the real pathname (`%P`) picks the merge: an `_index.md` below a
//! declared wiki root takes the index merge, the embedded script
//! [`INDEX_MERGE`] run by Bash; a page the wiki manages takes git's text
//! merge over settled stamps; and every other file takes git's text merge.
//! Both wiki merges keep the later `updated` stamp, and a clean index merge
//! gets the H1 and the row order `update` writes. The merge's exit code is
//! git's verdict, and no step around the merge changes it: a step that fails
//! leaves the files as the merge left them. A NUL byte in any input is a
//! binary conflict that keeps ours untouched, as in git's own merge.
//!
//! A wiki whose `.wiki/wiki.py` hook names its own class is merged as v1
//! merges one whose hook will not load: the engine runs no hook, so every
//! step that would run the wiki's class is left out.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use wiki_format::Index;
use wiki_format::IndexDelimiter;
use wiki_format::Link;
use wiki_format::ReadFieldError;
use wiki_format::patterns::H1_LINE;
use wiki_pytext::path;
use wiki_pytext::path::PurePath;
use wiki_pytext::text;
use wiki_pytext::unicode;

use crate::child;
use crate::child::RunChildError;
use crate::context::Context;
use crate::context::Interrupted;
use crate::filesystem;
use crate::filesystem::WriteAtomicError;
use crate::git;
use crate::git::Git;
use crate::git::IgnoreProbe;
use crate::git::InputError;
use crate::marker::DELIMITER;
use crate::plan;
use crate::read;
use crate::settings::SETTINGS;
use crate::settings::Settings;
use crate::stamp;
use crate::walk::INDEX;

/// The index merge, run by Bash with the boundaries read by the index parser.
pub static INDEX_MERGE: &str = include_str!("../../../wiki/_assets/git/merge_index.sh");

/// The name the index merge runs under, its `$0`.
const INDEX_MERGE_NAME: &str = "merge_index.sh";

/// The hook that names a wiki's own class.
const HOOK: &str = ".wiki/wiki.py";

/// The labels of a conflict's three sides, as the index merge labels them.
const LABELS: [&str; 6] = ["-L", "ours", "-L", "base", "-L", "theirs"];

/// The files git hands the driver, and what it says of the merge.
#[derive(Debug, Clone, Copy)]
pub struct MergeFiles<'a> {
    /// The common ancestor's copy (`%O`).
    pub base: &'a Path,
    /// The current branch's copy (`%A`), which receives the merge.
    pub ours: &'a Path,
    /// The other branch's copy (`%B`).
    pub theirs: &'a Path,
    /// The size of a conflict marker (`%L`), as git gives it.
    pub marker_size: &'a OsStr,
    /// The file's pathname in the repository (`%P`), read from the top of
    /// the work tree, where git runs the driver.
    pub pathname: &'a OsStr,
}

/// What the driver runs with besides the files.
#[derive(Debug, Clone, Copy)]
pub struct MergeEnvironment<'a> {
    /// The environment the merge's process runs in, the driver's own.
    pub env: &'a [(OsString, OsString)],
    /// How the engine runs git for a probe of the ignore rules.
    pub git: &'a Git,
    /// The folders a named zone's file is looked for in.
    pub tzpath: &'a [PathBuf],
    /// The working folder, where it can be read.
    pub cwd: Option<&'a Path>,
}

/// How the merge's process ended.
#[derive(Debug)]
pub struct Merged {
    /// The exit code the driver passes on to git, as v1's `SystemExit`
    /// gives it: 1 for a binary conflict, 255 for an unreadable input or
    /// a merge program's exit 128,
    /// otherwise the process's own code or, for a process a signal ended,
    /// the low byte of the negated signal.
    pub code: u8,
    /// What the merge wrote on stdout.
    pub stdout: Vec<u8>,
    /// What the merge wrote on stderr.
    pub stderr: Vec<u8>,
}

/// Merges `files` as v1's `_merge` command does, and returns how the
/// merge's process ended.
///
/// # Errors
///
/// Returns [`RunChildError`] where the merge's process cannot be started or
/// run, or where `context` asks the run to stop.
pub fn merge(
    files: MergeFiles<'_>,
    environment: MergeEnvironment<'_>,
    context: Context<'_>,
) -> Result<Merged, RunChildError> {
    // Settlement can replace the very line that holds a NUL byte. Git's
    // text merge exits 255 for both a binary file and a failed read, but
    // only the latter should stop the whole merge.
    let paths = [files.ours, files.base, files.theirs];
    let mut sides: [Vec<u8>; 3] = Default::default();
    for (side, contents) in paths.into_iter().zip(&mut sides) {
        context.check_interrupt()?;
        let (code, message) = match read::read_regular(Path::new(""), side) {
            Ok(bytes) if !bytes.contains(&0) => {
                *contents = bytes;
                continue;
            }
            Ok(_) => (
                1,
                format!("Cannot merge binary files: {}", path::diagnostic(side)),
            ),
            Err(error) => (255, error.to_string()),
        };
        return Ok(Merged {
            code,
            stdout: Vec::new(),
            stderr: format!("error: {message}\n").into_bytes(),
        });
    }
    // dispatch on the real pathname; git runs a driver at the top of the
    // work tree, so the pathname resolves from the working folder
    let parts = parts(files.pathname);
    let found = wiki_root(&parts);
    let index = found.is_some() && parts.last().is_some_and(|name| name == INDEX);
    let mut canonicalize = false;
    let mut keys = None;
    if let Some((root, depth)) = found {
        keys = generated_keys(&sides);
        if keys.is_some()
            && let Some(root) = engine(&root, environment.cwd)
        {
            let settings = Settings::new(root.clone(), environment.tzpath.to_vec());
            // Judge ours before settling the stamps or merging the index.
            canonicalize = index && str::from_utf8(&sides[0]).is_ok_and(keeps_form);
            let managed = if index {
                true
            } else if let Some(relative) = relative_text(&parts[depth..]) {
                manages_page(&root, &relative, &settings, environment.git, context)?
            } else {
                false
            };
            if managed {
                merge_stamps(&settings, paths, &mut sides, context)?;
            }
        }
    }
    let (program, args) = if index {
        let mut args = vec![
            OsString::from("-c"),
            OsString::from(INDEX_MERGE),
            OsString::from(INDEX_MERGE_NAME),
        ];
        args.extend(paths.map(OsString::from));
        args.push(files.marker_size.to_owned());
        // The script copies raw bytes. Even in undecodable prose the line
        // numbers agree with those of the text used to locate the fences.
        let mut base = None;
        for side in &sides {
            let text = String::from_utf8_lossy(side);
            let (block, body) = wiki_format::split_page(&text);
            let start = block.map_or(0, |(_, count)| count);
            let lines: Vec<&str> = body.split('\n').collect();
            // The checkout cannot supply the children of all three sides.
            // For a disputed break, compare the row with the common base.
            let delimiter = wiki_format::index_boundary(&lines, DELIMITER, |target| {
                let rows = base.get_or_insert_with(|| {
                    let text = String::from_utf8_lossy(&sides[1]);
                    wiki_format::parse_index(&text, DELIMITER)
                        .links
                        .into_iter()
                        .map(|link| (link.target, link.desc))
                        .collect::<HashMap<_, _>>()
                });
                rows.get(target).cloned()
            });
            let end = match delimiter {
                IndexDelimiter::Literal(i) => start + i + 1,
                _ => 0,
            };
            args.push(start.to_string().into());
            args.push(end.to_string().into());
        }
        // Byte-oriented awk needs whole UTF-8 sequences as alternatives.
        // The newline already separates records.
        let spaces = unicode::WHITESPACE
            .ranges()
            .iter()
            .cloned()
            .flatten()
            .filter(|&c| c != '\n')
            .map(String::from)
            .collect::<Vec<_>>()
            .join("|");
        args.push(spaces.into());
        args.extend(keys.unwrap_or_default().into_iter().map(OsString::from));
        ("bash", args)
    } else {
        let mut args: Vec<OsString> = git::OPTIONS.iter().map(OsString::from).collect();
        args.extend([
            OsString::from("merge-file"),
            flag("--marker-size=", files.marker_size),
        ]);
        args.extend(LABELS.iter().map(OsString::from));
        args.extend(paths.map(OsString::from));
        ("git", args)
    };
    drop(sides);
    let finished = child::run(program, &args, environment.env, None, context)?;
    // git merge-file counts conflicts up to 127. Exit 128 is a failure,
    // but git only stops the merge for a driver exit above 128. A process
    // a signal ended returns the negated signal, which Python exits with
    // modulo 256.
    let code = match finished.status.code() {
        Some(128) => 255,
        code => code
            .or_else(|| finished.status.signal().map(i32::wrapping_neg))
            .map_or(1, |code| code.to_le_bytes()[0]),
    };
    // bring a clean index merge's H1 and row order to update's form; a
    // conflicted merge is resolved by hand, then updated
    if canonicalize && (code == 0) {
        canonicalize_file(files.ours, context)?;
    }
    Ok(Merged {
        code,
        stdout: finished.stdout,
        stderr: finished.stderr,
    })
}

/// Returns an `_index.md`'s text with its H1 and link rows in the form
/// `update` writes, as v1's `canonicalize_index` does.
///
/// The index merge resolves the region above the delimiter without the
/// engine: the H1 rides ours, and each row only theirs holds is appended
/// below ours'. This rewrites the H1 from the text's own block, the title
/// or else the name, and moves every row to its place in `update`'s order,
/// rendered as `update` renders it. A heading or row block already in form
/// keeps its bytes. A text with no delimiter comes back as it is, as does one
/// with two rows for one target: only `update`, which reads the files, can
/// choose between them.
///
/// # Errors
///
/// Returns [`ReadFieldError`] where the title or the name cannot be read.
pub fn canonicalize_index(text: &str) -> Result<Cow<'_, str>, ReadFieldError> {
    let mut lines: Vec<Cow<'_, str>> = text.split('\n').map(Cow::Borrowed).collect();
    let borrowed: Vec<&str> = text.split('\n').collect();
    let (frontmatter, start) = match wiki_format::extract_frontmatter(&borrowed) {
        Some((frontmatter, start)) => (Some(frontmatter), start),
        None => (None, 0),
    };
    // find the first delimiter after the block, where the rows end
    let Some(end) = Index::delimiter_line(&borrowed[start..], DELIMITER).map(|i| start + i) else {
        return Ok(Cow::Borrowed(text));
    };
    // find the first row above it; the H1 sits before that
    let first = (start..end)
        .find(|&i| wiki_format::match_link_row(borrowed[i]).is_some())
        .unwrap_or(end);
    // rewrite the H1 from the title, else the name, as update resolves it
    let heading = match &frontmatter {
        Some(frontmatter) => {
            let title = frontmatter.title()?;
            if title.is_empty() {
                frontmatter.name()?.unwrap_or_default()
            } else {
                title
            }
        }
        None => String::new(),
    };
    if !heading.is_empty()
        && let Some(i) = (start..first).find(|&i| H1_LINE.match_start(borrowed[i]).is_some())
    {
        let line = format!("# {heading}");
        if text::rstrip(borrowed[i]) != line {
            lines[i] = Cow::Owned(line);
        }
    }
    // rows that share a target are one entry, which only update can choose
    // a row for
    let Index {
        links,
        user_content,
        ..
    } = wiki_format::parse_index(text, DELIMITER);
    let mut targets: Vec<Cow<'_, str>> = links
        .iter()
        .map(|link| unicode::nfc(&link.target))
        .collect();
    targets.sort_unstable();
    if targets.windows(2).any(|pair| pair[0] == pair[1]) {
        return Ok(Cow::Borrowed(text));
    }
    // Even in sorted order, rows from different branches can together
    // form a short conflict. Render changed rows as render_index does.
    let mut ordered: Vec<Link> = plan::sort_links(links.clone());
    wiki_format::escape_row_conflicts(frontmatter.as_ref(), &mut ordered, &user_content);
    if ordered != links {
        let rows = ordered.iter().flat_map(|link| {
            [
                Cow::Owned(wiki_format::format_link(
                    &link.target,
                    &link.label,
                    &link.desc,
                )),
                Cow::Borrowed(""),
            ]
        });
        lines.splice(first..end, rows);
    }
    Ok(Cow::Owned(lines.join("\n")))
}

/// Returns the names of `pathname` as `pathlib` reads them: no empty part
/// and no `.` part, and a `/` that opens it as its first.
fn parts(pathname: &OsStr) -> Vec<OsString> {
    Path::new(pathname)
        .components()
        .filter_map(|component| match component {
            Component::CurDir => None,
            component => Some(component.as_os_str().to_owned()),
        })
        .collect()
}

/// Returns the nearest folder above the file whose names are `parts` that
/// declares a wiki, with the count of its names, as v1's walk up the
/// pathname's `parents` finds it.
fn wiki_root(parts: &[OsString]) -> Option<(PathBuf, usize)> {
    let absolute = parts.first().is_some_and(|part| part == "/");
    let floor = usize::from(absolute);
    let top = parts.len().checked_sub(1)?.max(floor);
    (floor..=top).rev().find_map(|depth| {
        let folder: PathBuf = if depth == 0 {
            PathBuf::from(".")
        } else {
            parts[..depth].iter().collect()
        };
        folder.join(SETTINGS).is_file().then_some((folder, depth))
    })
}

/// Returns the root-relative text of the names `parts`, joined by `/`, or
/// `None` where one is not UTF-8.
fn relative_text(parts: &[OsString]) -> Option<String> {
    let names: Option<Vec<&str>> = parts.iter().map(|part| part.to_str()).collect();
    Some(names?.join("/"))
}

/// Returns `name` followed by `value`, one argument.
fn flag(name: &str, value: &OsStr) -> OsString {
    let mut flag = OsString::from(name);
    flag.push(value);
    flag
}

/// Returns the resolved root of the wiki at `root`, where the engine can
/// run its class: `None` for a wiki with a hook, which the engine never
/// runs, and where the working folder cannot be read to resolve a relative
/// root.
fn engine(root: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    if root.join(HOOK).exists() {
        return None;
    }
    path::realpath(root, cwd?).ok()
}

/// Keys whose values can be settled before merging. A flow or indented
/// mapping can be read, but inserting column-zero keys would break it.
/// A creation stamp continued below its key is an authored value too.
fn generated_keys(sides: &[Vec<u8>; 3]) -> Option<Vec<&'static str>> {
    let blocks = sides
        .each_ref()
        .map(|side| wiki_format::parse_page(&String::from_utf8_lossy(side)).0);
    if blocks
        .iter()
        .flatten()
        .any(|block| block.is_unaddressable() || block.is_nonmapping())
    {
        return None;
    }
    let [_, base, _] = &blocks;
    let mut keys = vec!["name"];
    if base.as_ref().is_none_or(|block| {
        block
            .read_field("created")
            .is_ok_and(|value| value.is_none_or(|stamp| stamp.is_empty()))
    }) {
        keys.push("created");
    }
    keys.push("updated");
    // The script replaces every line that looks like a bare key. Leave the
    // key to Git if that would miss a quoted or tagged key or overwrite a
    // continuation of an authored value such as a multiline description.
    keys.retain(|&key| {
        blocks.iter().flatten().all(|block| {
            // Copying a field between blocks can strand an alias on
            // either side. Keep each side's anchors and aliases together.
            if block.block().aliased
                && block
                    .field_text(key)
                    .is_some_and(|field| field.contains(['&', '*']))
            {
                return false;
            }
            let lines = block
                .as_str()
                .split('\n')
                .enumerate()
                .filter_map(|(i, line)| {
                    let (name, value) = text::lstrip_chars(line, "\u{feff}").split_once(':')?;
                    (text::rstrip_chars(name, " \t") == key
                        && (value.is_empty() || value.starts_with([' ', '\t', '\r'])))
                    .then_some(i + 1)
                });
            lines.eq(block.field_line(key))
        })
    });
    Some(keys)
}

/// Returns whether our index already has the form `update` writes.
fn keeps_form(text: &str) -> bool {
    canonicalize_index(text).is_ok_and(|canonical| canonical == text)
}

/// Rewrites the merged index at `ours` in the form [`canonicalize_index`]
/// gives, as v1's `_canonicalize_index` does: whole, through a write that
/// replaces the file, or not at all where it cannot be read or written.
///
/// # Errors
///
/// Returns [`RunChildError::Interrupted`] where `context` asks the run to
/// stop before the file is replaced.
fn canonicalize_file(ours: &Path, context: Context<'_>) -> Result<(), RunChildError> {
    let Some(text) = read_text(ours) else {
        return Ok(());
    };
    let Ok(canonical) = canonicalize_index(&text) else {
        return Ok(());
    };
    if canonical != text {
        write(ours, &canonical, context)?;
    }
    Ok(())
}

/// Restamps both sides of a wiki file's merge with the stamps it keeps, as
/// v1's `_merge_stamps` does: `updated` the later of the two sides', and
/// `created`, over a base without one, the earlier. Each side the
/// settlement changes is rewritten in place before the merge runs.
///
/// A side that cannot be read as UTF-8, a timestamp policy the settings
/// refuse, a block that cannot be read and a write that fails each leave
/// the rest of the sides as they are, and the merge settles the stamps
/// itself.
///
/// # Errors
///
/// Returns [`RunChildError::Interrupted`] where `context` asks the run to
/// stop before a side is replaced.
fn merge_stamps(
    settings: &Settings,
    paths: [&Path; 3],
    sides: &mut [Vec<u8>; 3],
    context: Context<'_>,
) -> Result<(), RunChildError> {
    let [Ok(ours), Ok(base), Ok(theirs)] = sides.each_ref().map(|side| str::from_utf8(side)) else {
        return Ok(());
    };
    let Ok(policy) = settings.timestamp() else {
        return Ok(());
    };
    let Ok((ours_settled, theirs_settled)) = stamp::settle_stamps(base, ours, theirs, policy)
    else {
        return Ok(());
    };
    // A multiline stamp can move the end of the block. Keep the text
    // whose boundaries the script will use in sync with each written side.
    for (side, settled) in [(0, ours_settled), (2, theirs_settled)] {
        if settled.as_bytes() != sides[side] {
            if !write(paths[side], &settled, context)? {
                break;
            }
            sides[side] = settled.into_bytes();
        }
    }
    Ok(())
}

/// Returns whether the wiki at `root` manages the page at `relative`, its
/// path below the root, as v1's `_manages_page` judges it: a Markdown page
/// other than an index, with no name that opens with a dot, that no exclude
/// pattern names and that the repository's ignore rules do not fence. A
/// failure to read the settings or to ask git reads as unmanaged.
///
/// # Errors
///
/// Returns [`RunChildError::Interrupted`] where `context` asks the run to
/// stop while git runs.
fn manages_page(
    root: &Path,
    relative: &str,
    settings: &Settings,
    git: &Git,
    context: Context<'_>,
) -> Result<bool, RunChildError> {
    let page = PurePath::new(relative);
    if (page.suffix() != ".md") || (page.name() == INDEX) {
        return Ok(false);
    }
    if relative.split('/').any(|part| part.starts_with('.')) {
        return Ok(false);
    }
    match settings.exclude() {
        Ok(exclude) if exclude.exclusions.excluded_by(relative).is_none() => {}
        _ => return Ok(false),
    }
    let candidates = [".", INDEX, relative];
    match git::check_ignore(git, root, candidates, context) {
        Ok(IgnoreProbe::Unavailable) => Ok(false),
        Ok(probe) => Ok(!probe.fences(relative.as_bytes())),
        Err(InputError::Git(RunChildError::Interrupted(interrupted))) => Err(interrupted.into()),
        Err(_) => Ok(false),
    }
}

/// Returns the text of the file at `path`, or `None` where it cannot be
/// read or is not UTF-8.
fn read_text(path: &Path) -> Option<String> {
    String::from_utf8(fs::read(path).ok()?).ok()
}

/// Writes `text` over the file at `path` through a write that replaces it,
/// and returns whether it did.
///
/// # Errors
///
/// Returns [`RunChildError::Interrupted`] where `context` asks the run to
/// stop before the file is replaced.
fn write(path: &Path, text: &str, context: Context<'_>) -> Result<bool, RunChildError> {
    match filesystem::write_atomic(path, text.as_bytes(), context) {
        Ok(()) => Ok(true),
        Err(WriteAtomicError::Interrupted(Interrupted)) => Err(Interrupted.into()),
        Err(_) => Ok(false),
    }
}
