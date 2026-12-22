//! Writes an [`Image`](crate::Image) as PNG: 8-bit RGBA, one `IDAT`, not interlaced.

/// Deflate level: about what the common encoders use by default.
const LEVEL: u8 = 6;
/// Bytes of one pixel.
const BPP: usize = 4;
/// Filter types of the PNG specification, section 9.2.
const SUB: u8 = 1;
const UP: u8 = 2;

/// The PNG document of `rgba`, `width` × `height` pixels of four bytes in rows from the top.
/// `None` for an image without pixels, or when `rgba` is not that long.
pub(crate) fn encode(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let row = (width as usize).checked_mul(BPP)?;
    let len = row.checked_mul(height as usize)?;
    if len == 0 || rgba.len() != len {
        return None;
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = [0; 13];
    header[..4].copy_from_slice(&width.to_be_bytes());
    header[4..8].copy_from_slice(&height.to_be_bytes());
    // Bit depth 8, colour type 6 (RGBA); deflate, the standard filters, no interlace.
    header[8..].copy_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, *b"IHDR", &header);
    let pixels = filtered(row, rgba);
    let data = miniz_oxide::deflate::compress_to_vec_zlib(&pixels, LEVEL);
    chunk(&mut out, *b"IDAT", &data);
    chunk(&mut out, *b"IEND", &[]);
    Some(out)
}

/// Every row behind its filter byte: the difference to the pixel on the left or to the one
/// above, whichever leaves the smaller sum of differences (the usual heuristic).
fn filtered(row: usize, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len() + rgba.len() / row);
    let cost = |bytes: &[u8]| -> u64 {
        bytes
            .iter()
            .map(|b| u64::from(b.cast_signed().unsigned_abs()))
            .sum()
    };
    let mut above = vec![0; row];
    let (mut sub, mut up) = (vec![0; row], vec![0; row]);
    for line in rgba.chunks_exact(row) {
        let left = std::iter::repeat_n(&0, BPP).chain(line);
        for (d, (a, b)) in sub.iter_mut().zip(line.iter().zip(left)) {
            *d = a.wrapping_sub(*b);
        }
        for (d, (a, b)) in up.iter_mut().zip(line.iter().zip(&above)) {
            *d = a.wrapping_sub(*b);
        }
        let (filter, best) = if cost(&sub) < cost(&up) {
            (SUB, &sub)
        } else {
            (UP, &up)
        };
        out.push(filter);
        out.extend_from_slice(best);
        above.copy_from_slice(line);
    }
    out
}

/// Appends a chunk: length, kind, data and the CRC of kind and data.
fn chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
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

/// The CRC-32 of ISO 3309 that PNG chunks end with.
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, b| {
        CRC_TABLE[usize::from((c as u8) ^ b)] ^ (c >> 8)
    })
}

#[cfg(test)]
mod tests {
    use crate::Image;

    fn decode(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut reader = png::Decoder::new(png).read_info().unwrap();
        let mut rgba = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut rgba).unwrap();
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        (info.width, info.height, rgba)
    }

    #[test]
    fn png_round_trips_pixels() {
        // Rows that favour each filter, noise, and every alpha, unrounded.
        let (width, height) = (61, 40);
        let mut state = 1u32;
        let rgba: Vec<u8> = (0..width * height)
            .flat_map(|i| {
                let (x, y) = (i % width, i / width);
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                match y % 4 {
                    0 => [x as u8, 7, 200, 255],
                    1 => [(x * 37) as u8, y as u8, 0, (i % 256) as u8],
                    2 => [(x * 37) as u8, y as u8, 1, (i % 256) as u8],
                    _ => (state >> 7).to_le_bytes(),
                }
            })
            .collect();
        let image = Image {
            width,
            height,
            rgba,
        };
        let png = image.to_png().unwrap();
        assert_eq!(decode(&png), (width, height, image.rgba));
        let dot = Image {
            width: 1,
            height: 1,
            rgba: vec![9, 8, 7, 3],
        };
        assert_eq!(decode(&dot.to_png().unwrap()).2, dot.rgba);
    }

    #[test]
    fn an_image_that_is_not_its_size_is_an_error() {
        for (width, height, len) in [(0, 0, 0), (4, 0, 0), (2, 2, 15), (u32::MAX, u32::MAX, 4)] {
            let image = Image {
                width,
                height,
                rgba: vec![0; len],
            };
            assert_eq!(image.to_png().unwrap_err().code, "render_failed");
        }
    }
}
