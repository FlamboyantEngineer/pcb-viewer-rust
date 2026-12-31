//! ZIP fixtures for the container reader and the assembly tests.

use ecad_model::crc::crc32;

/// An archive of files, stored or packed.
pub(crate) fn zip(files: &[(&str, &[u8])], is_stored: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut directory = Vec::new();
    for (name, data) in files {
        let packed = if is_stored {
            data.to_vec()
        } else {
            miniz_oxide::deflate::compress_to_vec(data, 6)
        };
        let mut about = Vec::new();
        for field in [20, 0, if is_stored { 0 } else { 8 }, 0, 0x21_u16] {
            about.extend(field.to_le_bytes());
        }
        for field in [crc32(data), packed.len() as u32, data.len() as u32] {
            about.extend(field.to_le_bytes());
        }
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0; 2]);
        directory.extend(b"PK\x01\x02\x14\x00");
        directory.extend(&about);
        directory.extend([0; 10]);
        directory.extend((out.len() as u32).to_le_bytes());
        directory.extend(name.as_bytes());
        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(packed);
    }
    let start = out.len() as u32;
    out.extend(&directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    for _ in 0..2 {
        out.extend((files.len() as u16).to_le_bytes());
    }
    out.extend((directory.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);
    out
}
