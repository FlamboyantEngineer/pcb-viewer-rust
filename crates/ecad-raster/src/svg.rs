//! SVG documents as pixels (feature `svg`), for drawings another program wrote.

use std::sync::{Arc, OnceLock};

use ecad_draw::{Rgba, lettering};
use resvg::usvg::{self, ImageHrefResolver, fontdb};
use resvg::{tiny_skia, tiny_skia::Pixmap};

use crate::frame::{MAX_PIXELS, MAX_SIDE};
use crate::{Error, Image, PictureSpec, Result};

/// The bundled faces, and `mono` for monospaced text.
fn fonts(mono: Option<&[u8]>) -> fontdb::Database {
    let mut db = fontdb::Database::new();
    db.load_font_data(lettering::SANS.to_vec());
    db.load_font_data(lettering::SERIF.to_vec());
    db.set_sans_serif_family("Liberation Sans");
    db.set_serif_family("Liberation Serif");
    if let Some(font) = mono {
        let known = db.len();
        db.load_font_data(font.to_vec());
        let added = db.faces().nth(known).and_then(|f| f.families.first());
        if let Some((name, _)) = added.cloned() {
            db.set_monospace_family(name);
        }
    }
    db
}

/// The fonts for `spec`. Those with the font of the process are kept.
fn fonts_for(spec: &PictureSpec<'_>) -> Arc<fontdb::Database> {
    static SHARED: OnceLock<(Option<&'static [u8]>, Arc<fontdb::Database>)> = OnceLock::new();
    if spec.mono_font.is_none() {
        let mono = lettering::mono();
        let (font, db) = SHARED.get_or_init(|| (mono, Arc::new(fonts(mono))));
        if font.is_some() == mono.is_some() {
            return db.clone();
        }
        return Arc::new(fonts(mono));
    }
    Arc::new(fonts(spec.mono_font))
}

/// The fonts that [`render_svg`] sets text in, for a caller that looks into a document before it
/// is drawn: `resvg::usvg::Options::fontdb`.
pub fn svg_fonts() -> Arc<fontdb::Database> {
    fonts_for(&PictureSpec::default())
}

/// The SVG document `svg` with its longer side `spec.max_px` pixels long, over `background`, or
/// see-through where nothing is drawn. Its text is set in the bundled faces, and monospaced text
/// in the font of `spec`, or that of the process ([`lettering::set_mono`]). A file or address the
/// document names is not opened.
///
/// # Errors
///
/// Fails with `invalid_svg` when the document cannot be read, and with `image_too_large` on more
/// than [`MAX_PIXELS`] pixels.
pub fn render_svg(svg: &str, background: Option<Rgba>, spec: &PictureSpec<'_>) -> Result<Image> {
    let options = usvg::Options {
        fontdb: fonts_for(spec),
        font_family: "sans-serif".into(),
        image_href_resolver: ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..ImageHrefResolver::default()
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options)
        .map_err(|e| Error::new("invalid_svg", e.to_string()))?;
    let size = tree.size();
    let scale = spec.max_px.clamp(1, MAX_SIDE) as f32 / size.width().max(size.height());
    let side = |v: f32| ((v * scale - 1e-3).ceil() as u32).clamp(1, MAX_SIDE);
    let (w, h) = (side(size.width()), side(size.height()));
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(Error::new(
            "image_too_large",
            format!("{w}×{h} px is more than {} megapixels", MAX_PIXELS >> 20),
        ));
    }
    let mut canvas =
        Pixmap::new(w, h).ok_or_else(|| Error::new("render_failed", "The image has no pixels"))?;
    if let Some(Rgba([r, g, b, a])) = background {
        canvas.fill(tiny_skia::Color::from_rgba8(r, g, b, a));
    }
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut canvas.as_mut(),
    );
    Ok(Image::from_pixmap(&canvas))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOCUMENT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"
        data-note="a > b"><rect x="80" y="30" width="40" height="40" fill="#f00"/></svg>"##;

    fn spec(max_px: u32) -> PictureSpec<'static> {
        PictureSpec {
            max_px,
            ..PictureSpec::default()
        }
    }

    /// PV-RAST-7.1: the longer side has the asked length, and the background is under the
    /// drawing, not in the document.
    #[test]
    fn a_document_is_drawn_over_the_background() {
        let white = render_svg(DOCUMENT, Some(Rgba::hex(0xff_ffff)), &spec(400)).unwrap();
        assert_eq!((white.width, white.height), (400, 200));
        for (x, y) in [(0, 0), (399, 0), (0, 199), (399, 199)] {
            assert_eq!(white.pixel(x, y), [255; 4]);
        }
        assert_eq!(white.pixel(200, 100), [255, 0, 0, 255]);
        let bare = render_svg(DOCUMENT, None, &spec(400)).unwrap();
        assert_eq!(bare.pixel(0, 0), [0; 4]);
        assert_eq!(bare.pixel(200, 100), [255, 0, 0, 255]);
    }

    /// PV-RAST-7.1: text needs no installed font.
    #[test]
    fn text_is_set_in_the_bundled_faces() {
        let text = |family: &str, spec: &PictureSpec<'_>| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text x="5" y="40" font-size="40" font-family="{family}">WiWi</text></svg>"#
            );
            render_svg(&svg, None, spec).unwrap()
        };
        let sans = text("sans-serif", &spec(200));
        assert!(sans.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
        assert_ne!(sans, text("serif", &spec(200)));
        let mono = PictureSpec {
            mono_font: Some(lettering::SERIF),
            ..spec(200)
        };
        assert_eq!(text("monospace", &mono), text("serif", &spec(200)));
    }

    /// PV-RAST-7.1: who reads a document first sees the text that is drawn.
    #[test]
    fn a_document_measured_with_the_same_fonts_has_its_text() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="50"><text x="5" y="40" font-size="40" font-family="serif">Wi</text></svg>"#;
        let width = |fontdb| {
            let options = usvg::Options {
                fontdb,
                ..usvg::Options::default()
            };
            let tree = usvg::Tree::from_str(svg, &options).unwrap();
            tree.root().abs_bounding_box().width()
        };
        assert!(width(svg_fonts()) > 30.0);
        assert!(width(Arc::default()) < 1.0, "no installed font is used");
    }

    /// PV-RAST-7.1: a document cannot show a file of this machine.
    #[test]
    fn files_the_document_names_are_not_opened() {
        let path = std::env::temp_dir().join(format!("raster-svg-{}.svg", std::process::id()));
        std::fs::write(&path, DOCUMENT).unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><image href="{}" width="200" height="100"/></svg>"#,
            path.display()
        );
        let image = render_svg(&svg, None, &spec(200));
        std::fs::remove_file(&path).unwrap();
        assert!(image.unwrap().rgba.iter().all(|v| *v == 0));
    }

    /// PV-RAST-7.1: what is no SVG, and too large a picture, are errors.
    #[test]
    fn a_broken_document_or_a_huge_picture_is_refused() {
        let code = |svg, px| render_svg(svg, None, &spec(px)).unwrap_err().code;
        assert_eq!(code("<svg", 100), "invalid_svg");
        assert_eq!(code(DOCUMENT, 16_000), "image_too_large");
    }
}
