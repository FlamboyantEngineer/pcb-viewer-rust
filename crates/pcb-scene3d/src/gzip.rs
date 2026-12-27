//! The gzip container (RFC 1952) around compressed model files (`.stpz`, `.wrz`, S3-15).
//!
//! The header and trailer are read here; the DEFLATE data inside is inflated with
//! `miniz_oxide`, never to more than a caller's limit. Concatenated members are joined, as
//! `gunzip` does.

use std::borrow::Cow;

use crate::loaders::ModelError;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

/// The largest model file inflated from a gzip container, bytes.
pub const MAX_INFLATED: usize = 256 << 20;

const INFLATED: ModelError = ModelError::TooLarge("uncompressed size");

const FHCRC: u8 = 0x02;
const FEXTRA: u8 = 0x04;
const FNAME: u8 = 0x08;
const FCOMMENT: u8 = 0x10;
const RESERVED: u8 = 0xe0;

/// Whether the bytes start with the gzip magic number.
pub fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// A model file as it is without its gzip container, or as given when it has none.
pub(crate) fn unpacked(bytes: &[u8]) -> Result<Cow<'_, [u8]>, ModelError> {
    if !is_gzip(bytes) {
        return Ok(Cow::Borrowed(bytes));
    }
    let inner = gunzip(bytes, MAX_INFLATED)?;
    // A gzip file inside a gzip file is not a model.
    if is_gzip(&inner) {
        return Err(ModelError::Unsupported);
    }
    Ok(Cow::Owned(inner))
}

/// The contents of a gzip file.
///
/// # Errors
///
/// [`ModelError::Damaged`] when it is not one, is cut or has a wrong length or CRC-32, and
/// [`ModelError::TooLarge`] when it would inflate to more than `limit` bytes.
pub fn gunzip(bytes: &[u8], limit: usize) -> Result<Vec<u8>, ModelError> {
    // `out[..written]` holds the inflated data; the rest is room for more. The room is kept
    // across members, so each byte of it is cleared once however many members there are.
    let mut out = Vec::new();
    let mut written = 0;
    let mut rest = bytes;
    loop {
        let body = header(rest).ok_or(ModelError::Damaged)?;
        let start = written;
        let used = inflate_raw(body, &mut out, &mut written, limit)?;
        let trailer = body.get(used..).and_then(|t| t.first_chunk::<8>());
        let &[c0, c1, c2, c3, s0, s1, s2, s3] = trailer.ok_or(ModelError::Damaged)?;
        let crc = u32::from_le_bytes([c0, c1, c2, c3]);
        let size = u32::from_le_bytes([s0, s1, s2, s3]);
        let member = &out[start..written];
        // ISIZE is the length modulo 2^32.
        if crc32(member) != crc || (member.len() & 0xffff_ffff) as u32 != size {
            return Err(ModelError::Damaged);
        }
        rest = &body[used + 8..];
        // Trailing zero padding after the last member is ignored, as gunzip does.
        if !is_gzip(rest) {
            out.truncate(written);
            let ends = rest.iter().all(|b| *b == 0);
            return ends.then_some(out).ok_or(ModelError::Damaged);
        }
    }
}

/// The DEFLATE data after a member's header.
fn header(bytes: &[u8]) -> Option<&[u8]> {
    if !is_gzip(bytes) || *bytes.get(2)? != 8 {
        return None;
    }
    let flags = *bytes.get(3)?;
    if flags & RESERVED != 0 {
        return None;
    }
    let mut at = 10;
    if flags & FEXTRA != 0 {
        let len = u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?);
        at += 2 + usize::from(len);
    }
    for flag in [FNAME, FCOMMENT] {
        if flags & flag != 0 {
            at += bytes.get(at..)?.iter().position(|b| *b == 0)? + 1;
        }
    }
    if flags & FHCRC != 0 {
        at += 2;
    }
    bytes.get(at..)
}

/// Inflates one raw DEFLATE stream from `input` into `out` from `written` on, and returns the
/// number of input bytes it used; fails when the stream is damaged or the data would exceed
/// `limit`. `out` only grows (by doubling, the first time from an estimate of the input), so
/// the bytes after `written` are room for the next stream.
fn inflate_raw(
    input: &[u8],
    out: &mut Vec<u8>,
    written: &mut usize,
    limit: usize,
) -> Result<usize, ModelError> {
    let mut state = InflateState::new_boxed(DataFormat::Raw);
    let mut used = 0;
    let room = |len: usize| {
        len.saturating_mul(2)
            .max(64 << 10)
            .min(limit.saturating_add(1))
    };
    if out.is_empty() {
        out.resize(room(input.len().saturating_mul(2)).max(1), 0);
    }
    loop {
        if *written == out.len() {
            if out.len() > limit {
                return Err(INFLATED);
            }
            out.resize(room(out.len()).max(out.len() + 1), 0);
        }
        let r = inflate(
            &mut state,
            &input[used..],
            &mut out[*written..],
            MZFlush::None,
        );
        used += r.bytes_consumed;
        *written += r.bytes_written;
        if *written > limit {
            return Err(INFLATED);
        }
        match r.status {
            Ok(MZStatus::StreamEnd) => return Ok(used),
            Ok(_) | Err(MZError::Buf) => {
                if *written < out.len() && r.bytes_consumed == 0 && r.bytes_written == 0 {
                    // Out of input before the end of the stream.
                    return Err(ModelError::Damaged);
                }
            }
            Err(_) => return Err(ModelError::Damaged),
        }
    }
}

// anti-slop: allow(copied-block) -- ecad-raster has this table too; neither crate depends on the other
const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

static CRC_TABLE: [u32; 256] = crc_table();

/// The CRC-32 of gzip (ISO 3309, reflected polynomial 0xEDB88320).
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, b| {
        CRC_TABLE[usize::from((c as u8) ^ b)] ^ (c >> 8)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A gzip member of `data` with the given header flags and fields.
    pub(crate) fn gzip(data: &[u8], name: Option<&str>) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
        if let Some(name) = name {
            out[3] |= FNAME;
            out.extend_from_slice(name.as_bytes());
            out.push(0);
        }
        out.extend(miniz_oxide::deflate::compress_to_vec(data, 6));
        out.extend(crc32(data).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn crc_matches_the_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn reads_members_with_header_fields_and_joins_them() {
        let text = b"#VRML V2.0 utf8\nShape {}\n".repeat(50);
        let mut file = gzip(&text, Some("box.wrl"));
        assert_eq!(gunzip(&file, MAX_INFLATED).as_deref(), Ok(&text[..]));
        // Extra field, comment and header CRC are skipped.
        let mut fancy = vec![0x1f, 0x8b, 8, FEXTRA | FCOMMENT | FHCRC, 0, 0, 0, 0, 0, 255];
        fancy.extend([3, 0, 1, 2, 3]);
        fancy.extend(b"a comment\0");
        fancy.extend([0xaa, 0xbb]);
        fancy.extend_from_slice(&gzip(b"second", None)[10..]);
        file.extend(&fancy);
        let mut joined = text;
        joined.extend(b"second");
        assert_eq!(gunzip(&file, MAX_INFLATED), Ok(joined));
    }

    #[test]
    fn rejects_damaged_and_oversized_files() {
        let data = vec![0u8; 1 << 20];
        let file = gzip(&data, None);
        assert!(file.len() < 4096);
        assert_eq!(gunzip(&file, 1 << 20).map(|d| d.len()), Ok(1 << 20));
        assert_eq!(gunzip(&file, (1 << 20) - 1), Err(INFLATED));
        // Truncated data, a wrong CRC, a wrong length, reserved flags, not gzip at all.
        assert_eq!(
            gunzip(&file[..file.len() - 9], MAX_INFLATED),
            Err(ModelError::Damaged)
        );
        let mut bad = file.clone();
        let n = bad.len();
        bad[n - 8] ^= 1;
        assert_eq!(gunzip(&bad, MAX_INFLATED), Err(ModelError::Damaged));
        let mut bad = file.clone();
        bad[n - 1] ^= 1;
        assert_eq!(gunzip(&bad, MAX_INFLATED), Err(ModelError::Damaged));
        let mut bad = file;
        bad[3] = 0x80;
        assert_eq!(gunzip(&bad, MAX_INFLATED), Err(ModelError::Damaged));
        assert_eq!(
            gunzip(b"ISO-10303-21;", MAX_INFLATED),
            Err(ModelError::Damaged)
        );
        assert_eq!(
            gunzip(&[0x1f, 0x8b], MAX_INFLATED),
            Err(ModelError::Damaged)
        );
    }

    #[test]
    fn many_members_inflate_in_linear_time() {
        // S3-5 (round 3): every member used to clear room for 8 times the rest of the file.
        let empty = gzip(b"", None);
        let one = |n: usize| {
            let file = empty.repeat(n);
            let t = std::time::Instant::now();
            assert_eq!(gunzip(&file, MAX_INFLATED), Ok(Vec::new()));
            t.elapsed()
        };
        let small = one(2_000);
        let large = one(32_000);
        // 16 times the members: linear is about 16 times the time, quadratic 256 times.
        assert!(
            large < small * 64 + std::time::Duration::from_millis(50),
            "{small:?} for 2000 members, {large:?} for 32000"
        );
        // Members that each add data still join, across the growth of the buffer.
        let piece = b"0123456789abcdef".repeat(4096);
        let file = gzip(&piece, None).repeat(40);
        assert_eq!(gunzip(&file, MAX_INFLATED), Ok(piece.repeat(40)));
    }

    /// PV-MOD-3.12
    #[cfg(feature = "step")]
    #[test]
    fn the_parts_of_a_compressed_file_are_read_and_coloured() {
        use crate::step::{parts, recolor};

        let step = include_bytes!("../tests/step-models/dimpled-tab.step");
        let packed = gzip(step, None);
        let list = parts(&packed).unwrap();
        assert_eq!(Ok(&list), parts(step).as_ref());
        let red = [1.0, 0.0, 0.0, 1.0];
        let colored = recolor(&packed, &[(&list[0], red)]).unwrap();
        assert_eq!(parts(&colored).unwrap()[0].color, Some(red));
    }
}
