//! Compressed files for tests.

/// A gzip file of `data` in one stored block, which has room for 64 KiB.
pub fn packed(data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).expect("small enough");
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3, 1];
    out.extend(length.to_le_bytes());
    out.extend((!length).to_le_bytes());
    out.extend(data);
    out.extend(ecad_model::crc::crc32(data).to_le_bytes());
    out.extend(u32::from(length).to_le_bytes());
    out
}
