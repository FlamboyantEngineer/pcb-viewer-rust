//! Pictures embedded in a drawing: their pixels with the feature `images`, or else a frame that
//! says that and what kind of picture is there.

use ecad_draw::{Anchor, Prim, Pt, TextFont, image_corners};
use ecad_model::geometry::{HAlign, TextMetrics, VAlign};
use tiny_skia::{Paint, Pixmap, Transform};

use crate::Frame;
use crate::raster::{paint_with, shape};

/// Draws the [`Prim::Image`] `prim`, moved by `to`; `brush` has the colour of the frame that
/// stands for a picture that is not read.
pub(crate) fn paint(
    pm: &mut Pixmap,
    prim: &Prim,
    images: &[ecad_draw::Image],
    brush: &Paint<'_>,
    frame: &Frame,
    to: Transform,
) {
    let Prim::Image {
        min,
        max,
        image,
        rotation,
        opacity,
    } = *prim
    else {
        return;
    };
    let corners = image_corners(min, max, rotation);
    if !(opacity > 0.0 && corners.iter().flatten().all(|v| v.is_finite())) {
        return;
    }
    let source = images.get(image);
    #[cfg(feature = "images")]
    if let Some(source) = source
        && pixels::paint(pm, source, corners, opacity, frame, to)
    {
        return;
    }
    let kind = source.map_or("", |s| s.mime.as_str());
    for part in placeholder(corners, kind, frame.mm_per_px()) {
        if let Some(s) = shape(&part, frame) {
            paint_with(pm, &s, brush, 1.0, to);
        }
    }
}

/// A frame with both diagonals, and the type of the picture in its upper left corner when there
/// is room for it. `pen` is the width of the lines.
fn placeholder(corners: [Pt; 4], kind: &str, pen: f32) -> Vec<Prim> {
    let [bl, br, tr, tl] = corners;
    let line = |points: Vec<Pt>, closed| Prim::Stroke {
        points,
        width: pen,
        closed,
    };
    let mut out = vec![
        line(corners.to_vec(), true),
        line(vec![tl, br], false),
        line(vec![tr, bl], false),
    ];
    let along = [br[0] - bl[0], br[1] - bl[1]];
    let up = [tl[0] - bl[0], tl[1] - bl[1]];
    let (width, depth) = (along[0].hypot(along[1]), up[0].hypot(up[1]));
    // A letter is about as wide as it is high.
    let height = (width * 0.8 / kind.len().max(1) as f32).min(depth * 0.2);
    if kind.is_empty() || kind.len() > 40 || height <= 0.0 {
        return out;
    }
    let inset = [height / width, 1.0 - height / depth];
    out.push(Prim::Text {
        text: kind.to_owned(),
        position: [0, 1].map(|k| bl[k] + along[k] * inset[0] + up[k] * inset[1]),
        height,
        rotation: along[1].atan2(along[0]).to_degrees(),
        anchor: Anchor {
            h: HAlign::Left,
            v: VAlign::Top,
        },
        mirrored: false,
        bold: false,
        italic: false,
        font: TextFont::Stroke,
        metrics: TextMetrics::KiCad,
        width: 0.0,
        thickness: 0.0,
        fit: 0.0,
        net_bars: false,
        line_spacing: 1.0,
        kicad_em: false,
    });
    out
}

#[cfg(feature = "images")]
mod pixels {
    use ecad_draw::{Image, Pt};
    use tiny_skia::{
        FillRule, FilterQuality, IntSize, Paint, PathBuilder, Pattern, Pixmap, SpreadMode,
        Transform,
    };

    use crate::Frame;

    /// Draws the pixels of `source` between `corners`; `false` when they cannot be read.
    pub(super) fn paint(
        pm: &mut Pixmap,
        source: &Image,
        corners: [Pt; 4],
        opacity: f32,
        frame: &Frame,
        to: Transform,
    ) -> bool {
        let [bl, br, tr, tl] = corners.map(|p| frame.to_px(p));
        let distance = |a: Pt, b: Pt| (a[0] - b[0]).hypot(a[1] - b[1]);
        // No finer than it is drawn, so that the reduction averages the pixels.
        let side = distance(bl, br).max(distance(bl, tl)).ceil().max(1.0) as u32;
        let Some(p) = source.pixels(side) else {
            return false;
        };
        let mut rgba = p.rgba;
        for [r, g, b, a] in rgba.as_chunks_mut::<4>().0 {
            for c in [r, g, b] {
                *c = (u16::from(*c) * u16::from(*a)).div_ceil(255) as u8;
            }
        }
        let Some(picture) =
            IntSize::from_wh(p.width, p.height).and_then(|size| Pixmap::from_vec(rgba, size))
        else {
            return false;
        };
        let mut outline = PathBuilder::new();
        outline.move_to(bl[0], bl[1]);
        for c in [br, tr, tl] {
            outline.line_to(c[0], c[1]);
        }
        outline.close();
        let Some(outline) = outline.finish() else {
            return false;
        };
        // From the pixels of the picture, whose first row runs from the upper left corner to
        // the upper right one, to those of the frame.
        let (w, h) = (p.width as f32, p.height as f32);
        let place = Transform::from_row(
            (tr[0] - tl[0]) / w,
            (tr[1] - tl[1]) / w,
            (bl[0] - tl[0]) / h,
            (bl[1] - tl[1]) / h,
            tl[0],
            tl[1],
        );
        let brush = Paint {
            shader: Pattern::new(
                picture.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Bilinear,
                opacity.min(1.0),
                place,
            ),
            anti_alias: true,
            ..Paint::default()
        };
        pm.fill_path(&outline, &brush, FillRule::Winding, to, None);
        true
    }
}
