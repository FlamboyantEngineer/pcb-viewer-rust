//! The pixels of an embedded [`Image`] (feature `images`), read by decoders in pure Rust that
//! also build for the web.

use image::{DynamicImage, ImageFormat, ImageReader, Limits};

use crate::Image;

/// Largest width or height an embedded image may declare.
const MAX_SIDE: u32 = 8192;

/// Most memory one image may take to decode, bytes.
const MAX_BYTES: u64 = 64 << 20;

/// A decoded picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Rows top to bottom, four bytes a pixel, alpha not multiplied in.
    pub rgba: Vec<u8>,
}

/// The picture in `data`, whose format its first bytes tell.
fn read(data: &[u8]) -> Option<DynamicImage> {
    let format = image::guess_format(data).ok()?;
    let known = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Bmp];
    if !known.contains(&format) {
        return None;
    }
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(MAX_BYTES);
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    let mut reader = ImageReader::with_format(std::io::Cursor::new(data), format);
    reader.limits(limits);
    reader.decode().ok()
}

impl Image {
    /// The pixels of a PNG, JPEG or BMP, made smaller when a side is longer than `max_side`.
    /// `None` for another format, damaged data, a side over 8192 pixels or one that needs more
    /// than 64 MiB.
    pub fn pixels(&self, max_side: u32) -> Option<Pixels> {
        let mut picture = read(&self.data)?;
        let side = max_side.max(1);
        if picture.width().max(picture.height()) > side {
            picture = picture.thumbnail(side, side);
        }
        let rgba = picture.into_rgba8();
        let (width, height) = rgba.dimensions();
        (width > 0 && height > 0).then(|| Pixels {
            width,
            height,
            rgba: rgba.into_raw(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(format: ImageFormat, width: u32, height: u32) -> Image {
        let mut data = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 0, 0]))
            .write_to(&mut data, format)
            .unwrap();
        Image {
            mime: "application/octet-stream".into(),
            data: data.into_inner(),
        }
    }

    /// PV-DRAW-1.11: the bytes tell the format, a long side is made shorter, and what cannot be
    /// read gives nothing.
    #[test]
    fn embedded_images_are_read_by_their_bytes_and_bounded() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Bmp] {
            let p = encoded(format, 40, 10).pixels(4096).unwrap();
            assert_eq!((p.width, p.height), (40, 10));
            assert!(p.rgba[0] > 190 && p.rgba[1] < 10 && p.rgba[3] == 255);
            let small = encoded(format, 40, 10).pixels(20).unwrap();
            assert_eq!((small.width, small.height), (20, 5));
        }
        assert_eq!(encoded(ImageFormat::Bmp, 8193, 1).pixels(64), None);
        let text = Image {
            mime: "image/png".into(),
            data: b"no picture".to_vec(),
        };
        assert_eq!(text.pixels(64), None);
        let mut cut = encoded(ImageFormat::Png, 40, 10);
        cut.data.truncate(40);
        assert_eq!(cut.pixels(64), None);
    }
}
