//! TZif headers and binary records. Sizes stay in `u64` until slicing so
//! the sums of the six 32-bit counts fit even on a 32-bit host.

use std::str;

use crate::time::SECONDS_PER_DAY;
use crate::time::tzif::Block;
use crate::time::tzif::LocalType;
use crate::time::tzif::UnusableError;
use crate::time::tzif::rule;

const MAGIC: &[u8] = b"TZif";

/// A header starts with the magic, a version byte and 15 reserved bytes.
/// Its final six words give the sizes of the following sections.
const COUNTS_START: usize = MAGIC.len() + 1 + 15;
const HEADER_BYTES: usize = COUNTS_START + size_of::<[u32; 6]>();

/// A local time type encodes an offset, a daylight flag and an index.
const TYPE_BYTES: usize = size_of::<i32>() + 2;

/// Jiff requires both ends of an abbreviation to fit in one-byte indices.
const ABBREVIATION_WINDOW: usize = u8::MAX as usize + 1;

/// Checks how `zoneinfo` selects the block before validating its contents.
/// A NUL version selects the 32-bit block. Otherwise the first block only
/// determines the position of the 64-bit header.
pub(super) fn parse(data: &[u8]) -> Result<Block<'_>, UnusableError> {
    if !data.is_empty() && MAGIC.starts_with(data) {
        return Err(UnusableError::Short);
    }
    let version = version_byte(data)?;
    // The digit 1 selects the first block in zoneinfo and the second in Jiff.
    if version == b'1' {
        return Err(UnusableError::VersionOne);
    }
    let first = Counts::read(data).ok_or(UnusableError::Short)?;
    if version == 0 {
        first.check()?;
        let (block, _) = block(&data[HEADER_BYTES..], first, |bytes| {
            i64::from(i32::from_be_bytes(bytes))
        })?;
        return Ok(block);
    }
    let data = first.after_block(data, size_of::<i32>());
    // Header discrepancies precede count errors, unless a negative count
    // prevents zoneinfo from locating the second header.
    if first.fits_signed_counts() {
        check_second_header(data)?;
    }
    first.check()?;
    let second = Counts::read(data).ok_or(UnusableError::Short)?;
    second.check()?;
    let (mut block, rest) = block(&data[HEADER_BYTES..], second, i64::from_be_bytes)?;
    block.rule = rule::parse(rest)?;
    Ok(block)
}

/// A second version below 2 makes `zoneinfo` ignore any footer rule.
fn check_second_header(data: &[u8]) -> Result<(), UnusableError> {
    if data.len() <= MAGIC.len() {
        return Err(UnusableError::Short);
    }
    if version_byte(data)? < b'2'
        && let Some(second) = Counts::read(data)
    {
        let rest = second.after_block(data, size_of::<i64>());
        if rest.starts_with(b"\n") && !rest.starts_with(b"\n\n") {
            return Err(UnusableError::VersionBelow);
        }
    }
    Ok(())
}

fn version_byte(data: &[u8]) -> Result<u8, UnusableError> {
    match data
        .strip_prefix(MAGIC)
        .and_then(|rest| rest.first())
        .copied()
    {
        Some(byte @ (0 | b'0'..=b'9')) => Ok(byte),
        _ => Err(UnusableError::NoData),
    }
}

#[derive(Debug, Clone, Copy)]
struct Counts {
    ut: u64,
    standard: u64,
    leaps: u64,
    times: u64,
    types: u64,
    chars: u64,
}

impl Counts {
    fn read(data: &[u8]) -> Option<Self> {
        let bytes = data.get(COUNTS_START..HEADER_BYTES)?;
        let (fields, _) = bytes.as_chunks::<{ size_of::<u32>() }>();
        let mut fields = fields
            .iter()
            .map(|&word| u64::from(u32::from_be_bytes(word)));
        Some(Self {
            ut: fields.next()?,
            standard: fields.next()?,
            leaps: fields.next()?,
            times: fields.next()?,
            types: fields.next()?,
            chars: fields.next()?,
        })
    }

    fn fits_signed_counts(&self) -> bool {
        [
            self.ut,
            self.standard,
            self.leaps,
            self.times,
            self.types,
            self.chars,
        ]
        .into_iter()
        .all(|count| i32::try_from(count).is_ok())
    }

    fn check(self) -> Result<(), UnusableError> {
        let valid_indicators = |count| count == 0 || count == self.types;
        if self.types == 0
            || self.chars == 0
            || !valid_indicators(self.ut)
            || !valid_indicators(self.standard)
        {
            return Err(UnusableError::Malformed);
        }
        Ok(())
    }

    /// Section lengths in wire order. Each leap record adds a signed
    /// 32-bit correction to its timestamp.
    fn section_sizes(self, time_bytes: usize) -> [u64; 7] {
        [
            self.times * time_bytes as u64,
            self.times,
            self.types * TYPE_BYTES as u64,
            self.chars,
            self.leaps * (time_bytes + size_of::<i32>()) as u64,
            self.standard,
            self.ut,
        ]
    }

    /// Skips the header and all the sections it counts. A seek beyond the
    /// file leaves no data, just as a Python slice does.
    fn after_block(self, data: &[u8], time_bytes: usize) -> &[u8] {
        let end = HEADER_BYTES as u64 + self.section_sizes(time_bytes).iter().sum::<u64>();
        usize::try_from(end)
            .ok()
            .and_then(|end| data.get(end..))
            .unwrap_or_default()
    }
}

/// The decoder fixes the signed timestamp width for both transition and
/// leap records. Python and Jiff both ignore the leap corrections.
fn block<const WIDTH: usize>(
    mut data: &[u8],
    counts: Counts,
    decode: impl Fn([u8; WIDTH]) -> i64,
) -> Result<(Block<'_>, &[u8]), UnusableError> {
    let mut take = |size: u64| {
        let (part, after) = usize::try_from(size)
            .ok()
            .and_then(|size| data.split_at_checked(size))
            .ok_or(UnusableError::Short)?;
        data = after;
        Ok(part)
    };
    let [times, indices, records, names, leaps, standard, ut] = counts.section_sizes(WIDTH);
    let (times, _) = take(times)?.as_chunks::<WIDTH>();
    let indices = take(indices)?;
    if indices
        .iter()
        .any(|&index| u64::from(index) >= counts.types)
    {
        return Err(UnusableError::Malformed);
    }
    let (records, _) = take(records)?.as_chunks::<TYPE_BYTES>();
    // An invalid offset takes precedence even over a truncated name table.
    let offsets = records
        .iter()
        .map(|&[a, b, c, d, ..]| i32::from_be_bytes([a, b, c, d]));
    if offsets
        .clone()
        .any(|offset| offset <= -SECONDS_PER_DAY || offset >= SECONDS_PER_DAY)
    {
        return Err(UnusableError::Offset);
    }
    let names = str::from_utf8(take(names)?)
        .ok()
        .ok_or(UnusableError::Malformed)?;
    let mut types = Vec::with_capacity(records.len());
    for (offset, &[.., daylight, index]) in offsets.zip(records) {
        let start = usize::from(index);
        let name = names.get(start..).ok_or(UnusableError::Malformed)?;
        let bytes = name.as_bytes();
        let end = bytes
            .iter()
            .take(ABBREVIATION_WINDOW - start)
            .position(|&byte| byte == 0)
            .ok_or(UnusableError::Malformed)?;
        types.push(LocalType {
            offset,
            daylight,
            abbreviation: &bytes[..end],
        });
    }
    take(leaps)?;
    let standard = take(standard)?;
    let ut = take(ut)?;
    // Missing indicators default to zero. UT requires standard time.
    if standard.iter().any(|&flag| flag > 1)
        || ut
            .iter()
            .enumerate()
            .any(|(index, &flag)| flag > standard.get(index).copied().unwrap_or(0))
    {
        return Err(UnusableError::Malformed);
    }
    let block = Block {
        times: times.iter().copied().map(decode).collect(),
        indices,
        types,
        rule: None,
    };
    Ok((block, data))
}
