//! Embedded images as textures of the canvas (feature `images`).

use egui::ColorImage;

/// Largest side of an uploaded texture; larger images are scaled down to it.
const MAX_TEXTURE_SIDE: usize = 4096;

/// The pixels of an embedded image that [`ecad_draw::Image::pixels`] reads, for a texture of at
/// most `max_side` pixels a side.
pub(super) fn pixels(image: &ecad_draw::Image, max_side: usize) -> Option<ColorImage> {
    let side = max_side.clamp(1, MAX_TEXTURE_SIDE) as u32;
    let p = image.pixels(side)?;
    let size = [p.width as usize, p.height as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, &p.rgba))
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
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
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

    /// PV-V2D-4.3
    #[test]
    fn an_embedded_image_becomes_a_texture_that_the_card_takes() {
        let image = |data| ecad_draw::Image {
            mime: "image/png".into(),
            data,
        };
        let p = pixels(&image(png(4, 2)), 4096).unwrap();
        assert_eq!(p.resolution(), [4, 2]);
        assert_eq!(p.pixels()[0], egui::Color32::from_rgb(255, 0, 0));
        assert_eq!(p.pixels()[3], egui::Color32::from_rgb(0, 0, 255));
        let p = pixels(&image(bmp()), 4096).unwrap();
        assert_eq!(p.pixels()[1], egui::Color32::from_rgb(0, 255, 0));
        let p = pixels(&image(png(300, 30)), 100).unwrap();
        assert_eq!(p.resolution(), [100, 10]);
        assert!(pixels(&image(b"not an image".to_vec()), 4096).is_none());
    }
}
