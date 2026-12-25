//! Batched reads of the committed texts of changed files.

use std::collections::HashMap;
use std::path::Path;
use std::str;

use crate::context::Context;
use crate::edited::EditedError;
use crate::git::Git;

/// Lists the common subtree once and reads its requested blobs by object ID.
/// Asking for each `HEAD:<path>` separately rereads the enclosing trees for
/// every file, which is quadratic for a large folder.
pub(super) fn texts<'n>(
    git: &Git,
    root: &Path,
    names: &[&'n str],
    context: Context<'_>,
) -> Result<HashMap<&'n str, String>, EditedError> {
    let pathspec = format!("./{}", enclosing_folder(names));
    let args = ["ls-tree", "-r", "-z", "HEAD", "--", &pathspec];
    let Some(listing) = git.stdout(root, &args, None, context)? else {
        return Ok(HashMap::new());
    };
    let (asked, payload) = batch_request(&listing, names);
    if asked.is_empty() {
        return Ok(HashMap::new());
    }
    let Some(output) = git.stdout(root, &["cat-file", "--batch"], Some(payload), context)? else {
        return Ok(HashMap::new());
    };
    read_batch(&asked, &output)
}

/// Limits the pathspec to shared ASCII components. With
/// `core.precomposeUnicode` Git can compose an argument that HEAD stores
/// decomposed, missing the folder entirely.
fn enclosing_folder(names: &[&str]) -> String {
    let mut folders = names.iter().map(|name| {
        name.rsplit_once('/')
            .map_or("", |(folder, _)| folder)
            .split('/')
            .take_while(|part| part.is_ascii())
    });
    let mut common: Vec<_> = folders.next().into_iter().flatten().collect();
    for parts in folders {
        let shared = common
            .iter()
            .copied()
            .zip(parts)
            .take_while(|(left, right)| left == right)
            .count();
        common.truncate(shared);
    }
    common.join("/")
}

/// Pairs each requested name present in HEAD with a line of `cat-file` input.
/// Keep only requested objects, even if the listing spans the entire wiki.
fn batch_request<'n>(listing: &[u8], names: &[&'n str]) -> (Vec<&'n str>, Vec<u8>) {
    let mut objects: HashMap<_, _> = names.iter().map(|name| (name.as_bytes(), None)).collect();
    for entry in listing.split(|&byte| byte == 0) {
        // Each record is `<mode> <type> <object>\t<path>`. A path can
        // itself contain tabs, and only blobs have text to compare.
        let Some(tab) = entry.iter().position(|&byte| byte == b'\t') else {
            continue;
        };
        if let Some(slot) = objects.get_mut(&entry[tab + 1..])
            && let Some([_, b"blob", object]) = fields(&entry[..tab])
        {
            *slot = Some(object);
        }
    }
    let mut asked = Vec::new();
    let mut payload = Vec::new();
    for &name in names {
        if let Some(object) = objects[name.as_bytes()] {
            asked.push(name);
            payload.extend_from_slice(object);
            payload.push(b'\n');
        }
    }
    (asked, payload)
}

/// Reads one header per request. A missing object has no body. For other
/// types the byte count, never a newline in the content, locates the next
/// header.
fn read_batch<'n>(
    names: &[&'n str],
    mut output: &[u8],
) -> Result<HashMap<&'n str, String>, EditedError> {
    let mut texts = HashMap::new();
    for &name in names {
        let end = output
            .iter()
            .position(|&byte| byte == b'\n')
            .ok_or(EditedError::BatchCutShort)?;
        let header = &output[..end];
        output = &output[end + 1..];
        let Some([_, kind, size]) = fields(header) else {
            continue;
        };
        if size.is_empty() || !size.iter().all(u8::is_ascii_digit) {
            continue;
        }
        // Python slices truncate at the end of the buffer even when the
        // reported size is too large to fit in a machine index.
        let size = str::from_utf8(size)
            .expect("ASCII digits are valid UTF-8")
            .parse::<usize>()
            .unwrap_or(usize::MAX);
        let (data, rest) = output.split_at(size.min(output.len()));
        output = rest.get(1..).unwrap_or_default();
        if kind == b"blob" {
            // A non-UTF-8 body can still have a readable ASCII stamp.
            texts.insert(name, String::from_utf8_lossy(data).into_owned());
        }
    }
    Ok(texts)
}

/// Both the tree entry and the batch header have exactly three fields.
fn fields(header: &[u8]) -> Option<[&[u8]; 3]> {
    let mut fields = header.split(|&byte| byte == b' ');
    let record = [fields.next()?, fields.next()?, fields.next()?];
    fields.next().is_none().then_some(record)
}
