//! The gzip container (RFC 1952) around compressed model files (`.stpz`, `.wrz`, S3-15).
//!
//! The header and trailer are read here; the DEFLATE data inside is inflated with
//! `miniz_oxide`, never to more than a caller's limit. Concatenated members are joined, as
//! `gunzip` does.

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

/// The largest model file inflated from a gzip container, bytes.
pub const MAX_INFLATED: usize = 256 << 20;

const FHCRC: u8 = 0x02;
const FEXTRA: u8 = 0x04;
const FNAME: u8 = 0x08;
const FCOMMENT: u8 = 0x10;
const RESERVED: u8 = 0xe0;

/// Whether the bytes start with the gzip magic number.
pub fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// The contents of a gzip file, or `None` when it is not one, is damaged (bad header,
/// truncated data, wrong length or CRC-32) or would inflate to more than `limit` bytes.
pub fn gunzip(bytes: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = bytes;
    loop {
        let body = header(rest)?;
        let start = out.len();
        let used = inflate_raw(body, &mut out, limit)?;
        let trailer = body.get(used..used + 8)?;
        let crc = u32::from_le_bytes(trailer[..4].try_into().ok()?);
        let size = u32::from_le_bytes(trailer[4..].try_into().ok()?);
        let member = &out[start..];
        // ISIZE is the length modulo 2^32.
        if crc32(member) != crc || (member.len() & 0xffff_ffff) as u32 != size {
            return None;
        }
        rest = &body[used + 8..];
        // Trailing zero padding after the last member is ignored, as gunzip does.
        if !is_gzip(rest) {
            return rest.iter().all(|b| *b == 0).then_some(out);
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

/// Inflates one raw DEFLATE stream from `input`, appending to `out`, and returns the number of
/// input bytes it used; `None` when the stream is damaged or `out` would exceed `limit`.
fn inflate_raw(input: &[u8], out: &mut Vec<u8>, limit: usize) -> Option<usize> {
    let mut state = InflateState::new_boxed(DataFormat::Raw);
    let mut used = 0;
    let mut written = out.len();
    let room = |len: usize| {
        len.saturating_mul(2)
            .max(64 << 10)
            .min(limit.saturating_add(1))
    };
    out.resize(room(written + input.len() * 4).max(written + 1), 0);
    loop {
        let r = inflate(
            &mut state,
            &input[used..],
            &mut out[written..],
            MZFlush::None,
        );
        used += r.bytes_consumed;
        written += r.bytes_written;
        if written > limit {
            return None;
        }
        match r.status {
            Ok(MZStatus::StreamEnd) => {
                out.truncate(written);
                return Some(used);
            }
            Ok(_) | Err(MZError::Buf) => {
                if written == out.len() {
                    if out.len() > limit {
                        return None;
                    }
                    out.resize(room(out.len()).max(out.len() + 1), 0);
                } else if r.bytes_consumed == 0 && r.bytes_written == 0 {
                    // Out of input before the end of the stream.
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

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
        assert_eq!(gunzip(&file, MAX_INFLATED).as_deref(), Some(&text[..]));
        // Extra field, comment and header CRC are skipped.
        let mut fancy = vec![0x1f, 0x8b, 8, FEXTRA | FCOMMENT | FHCRC, 0, 0, 0, 0, 0, 255];
        fancy.extend([3, 0, 1, 2, 3]);
        fancy.extend(b"a comment\0");
        fancy.extend([0xaa, 0xbb]);
        fancy.extend_from_slice(&gzip(b"second", None)[10..]);
        file.extend(&fancy);
        let mut joined = text.clone();
        joined.extend(b"second");
        assert_eq!(gunzip(&file, MAX_INFLATED), Some(joined));
    }

    #[test]
    fn rejects_damaged_and_oversized_files() {
        let data = vec![0u8; 1 << 20];
        let file = gzip(&data, None);
        assert!(file.len() < 4096);
        assert_eq!(gunzip(&file, 1 << 20).map(|d| d.len()), Some(1 << 20));
        assert_eq!(gunzip(&file, (1 << 20) - 1), None);
        // Truncated data, a wrong CRC, a wrong length, reserved flags, not gzip at all.
        assert_eq!(gunzip(&file[..file.len() - 9], MAX_INFLATED), None);
        let mut bad = file.clone();
        let n = bad.len();
        bad[n - 8] ^= 1;
        assert_eq!(gunzip(&bad, MAX_INFLATED), None);
        let mut bad = file.clone();
        bad[n - 1] ^= 1;
        assert_eq!(gunzip(&bad, MAX_INFLATED), None);
        let mut bad = file.clone();
        bad[3] = 0x80;
        assert_eq!(gunzip(&bad, MAX_INFLATED), None);
        assert_eq!(gunzip(b"ISO-10303-21;", MAX_INFLATED), None);
        assert_eq!(gunzip(&[0x1f, 0x8b], MAX_INFLATED), None);
    }
}
