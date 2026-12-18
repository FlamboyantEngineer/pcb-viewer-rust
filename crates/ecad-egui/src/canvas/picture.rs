//! Decoding of embedded images for the canvas (feature `images`): PNG, JPEG and BMP, with
//! pure-Rust decoders that also build for the web.

use egui::ColorImage;
use image::{ImageFormat, ImageReader, Limits};

/// Largest width or height a source image may declare; larger ones are not decoded.
const MAX_DECODED_SIDE: u32 = 8192;

/// Most memory one decode may allocate (an 8-bit RGBA image of 4096 × 4096).
const MAX_DECODED_BYTES: u64 = 64 << 20;

/// Largest side of an uploaded texture; larger images are scaled down to it.
pub(super) const MAX_TEXTURE_SIDE: usize = 4096;

/// The pixels of an embedded PNG, JPEG or BMP image (recognised by its bytes, not its stated
/// type), scaled down to fit `max_side` pixels on each side. `None` for any other format, a
/// corrupt image, or one larger than the decode bounds.
pub(super) fn decode(data: &[u8], max_side: usize) -> Option<ColorImage> {
    let mut reader = ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format()?,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Bmp
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODED_SIDE);
    limits.max_image_height = Some(MAX_DECODED_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let mut picture = reader.decode().ok()?;
    let side = max_side.clamp(1, MAX_TEXTURE_SIDE) as u32;
    if picture.width() > side || picture.height() > side {
        picture = picture.thumbnail(side, side);
    }
    let rgba = picture.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    if size[0] == 0 || size[1] == 0 {
        return None;
    }
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PNG of `w` × `h` pixels, red on the left half and blue on the right.
    pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, _| {
            if x < w / 2 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// A 2 × 1 24-bit BMP: a red pixel, then a green one.
    pub(crate) fn bmp() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(b"BM");
        b.extend(62u32.to_le_bytes()); // file size
        b.extend([0; 4]);
        b.extend(54u32.to_le_bytes()); // pixel data offset
        b.extend(40u32.to_le_bytes()); // BITMAPINFOHEADER
        b.extend(2i32.to_le_bytes());
        b.extend(1i32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(24u16.to_le_bytes());
        b.extend([0; 4]); // BI_RGB
        b.extend(8u32.to_le_bytes());
        b.extend([0; 16]);
        b.extend([0, 0, 255, 0, 255, 0, 0, 0]); // BGR, BGR, row padding
        b
    }

    /// A JPEG of 8 × 8 grey pixels.
    fn jpeg() -> Vec<u8> {
        let img = image::GrayImage::from_pixel(8, 8, image::Luma([128]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    /// The PNG chunk checksum (CRC-32, IEEE).
    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = 0xffff_ffff_u32;
        for &b in bytes {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    (c >> 1) ^ 0xedb8_8320
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    #[test]
    fn png_jpeg_and_bmp_decode() {
        let p = decode(&png(4, 2), 4096).unwrap();
        assert_eq!(p.resolution(), [4, 2]);
        assert_eq!(p.pixels()[0], egui::Color32::from_rgb(255, 0, 0));
        assert_eq!(p.pixels()[3], egui::Color32::from_rgb(0, 0, 255));
        let b = decode(&bmp(), 4096).unwrap();
        assert_eq!(b.resolution(), [2, 1]);
        assert_eq!(b.pixels()[0], egui::Color32::from_rgb(255, 0, 0));
        assert_eq!(b.pixels()[1], egui::Color32::from_rgb(0, 255, 0));
        let j = decode(&jpeg(), 4096).unwrap();
        assert_eq!(j.resolution(), [8, 8]);
        assert!(j.pixels().iter().all(|c| c.r().abs_diff(128) <= 2));
    }

    #[test]
    fn large_images_are_scaled_down_and_oversized_or_corrupt_ones_refused() {
        let p = decode(&png(300, 30), 100).unwrap();
        assert_eq!(p.resolution(), [100, 10]);
        // A PNG header that declares 100 000 × 100 000 pixels is refused before decoding.
        // The IHDR chunk keeps a valid checksum, so only the bounds refuse it.
        let mut huge = png(1, 1);
        huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&100_000u32.to_be_bytes());
        let crc = crc32(&huge[12..29]);
        huge[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(decode(&huge, 4096).is_none());
        // The same image at its real size decodes: the checksum is right.
        let mut small = huge.clone();
        small[16..20].copy_from_slice(&1u32.to_be_bytes());
        small[20..24].copy_from_slice(&1u32.to_be_bytes());
        let crc = crc32(&small[12..29]);
        small[29..33].copy_from_slice(&crc.to_be_bytes());
        assert!(decode(&small, 4096).is_some());
        assert!(decode(b"not an image", 4096).is_none());
        assert!(decode(&png(4, 4)[..20], 4096).is_none());
        // Other formats are not decoded even when recognised.
        assert!(decode(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;", 4096).is_none());
    }
}
