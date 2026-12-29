//! Styled board images painted straight from the display list with tiny-skia, the same
//! picture the SVG writer describes, without writing and parsing an SVG document.

use std::borrow::Cow;

use ecad_draw::{DrawLayer, Drawing, Prim, Rgba};
use tiny_skia::{BlendMode, Color, Paint, Pixmap, Shader, Transform};

use crate::embedded;
use crate::raster::{Image, Shape, paint_with, rings_path, shape};
use crate::{Error, ErrorCode, Frame, Result};

/// `layers` of `d` on `frame`'s pixels, as `ecad_svg::render_drawing` draws them: the
/// background, the substrate, then each layer composited at its own opacity. Within a layer,
/// items paint over each other in order and each clear item erases what the layer drew before
/// it. `layers` stand in the place of those of `d`, which has the embedded pictures they name.
pub(crate) fn render(d: &Drawing, layers: &[Cow<'_, DrawLayer>], frame: &Frame) -> Result<Image> {
    let mut canvas = Pixmap::new(frame.width, frame.height)
        .ok_or_else(|| Error::new(ErrorCode::RenderFailed, "The image has no pixels"))?;
    canvas.fill(color(d.background));
    for (rings, c) in d.substrate.iter().chain(&d.substrate_regions) {
        if let Some(s) = rings_path(rings, frame, true).map(Shape::Fill) {
            let brush = brush(color(*c), BlendMode::SourceOver);
            paint_with(&mut canvas, &s, &brush, 0.0, Transform::identity());
        }
    }
    for l in layers {
        // Paint and composite only the pixels the layer can touch: most layers of a board
        // cover a small part of it.
        let Some([x, y, w, h]) = layer_rect(l, frame) else {
            continue;
        };
        let Some(mut layer) = Pixmap::new(w, h) else {
            continue;
        };
        let to = Transform::from_translate(-(x as f32), -(y as f32));
        paint_layer(&mut layer, l, &d.images, frame, to);
        let opacity = f32::from(l.color.0[3]) / 255.0;
        lay_over(&mut canvas, &layer, (x as usize, y as usize), opacity);
    }
    Ok(Image::from_pixmap(&canvas))
}

/// Paints `layer` over `canvas` with its upper left pixel at `(x, y)`, all of it inside: what
/// `Pixmap::draw_pixmap` does, to the last bit, which works out every pixel. Most of a layer is
/// clear, and most other pixels have the two colours of the one before.
fn lay_over(canvas: &mut Pixmap, layer: &Pixmap, (x, y): (usize, usize), opacity: f32) {
    let (width, wide) = (canvas.width() as usize, layer.width() as usize);
    let (canvas, layer) = (
        canvas.data_mut().as_chunks_mut().0,
        layer.data().as_chunks(),
    );
    let mut last = None;
    let rows = canvas.chunks_exact_mut(width).skip(y);
    for (below, above) in rows.zip(layer.0.chunks_exact(wide)) {
        for (under, &over) in below.iter_mut().skip(x).zip(above) {
            if over[3] == 0 {
                continue;
            }
            let colors = (over, *under);
            *under = match last {
                Some((same, mixed)) if same == colors => mixed,
                _ => mix(over, *under, opacity),
            };
            last = Some((colors, *under));
        }
    }
}

/// `over` at `opacity` on `under`, both premultiplied, in the arithmetic of tiny-skia.
fn mix(over: [u8; 4], under: [u8; 4], opacity: f32) -> [u8; 4] {
    const UNIT: f32 = 1.0 / 255.0;
    let clear = 1.0 - f32::from(over[3]) * UNIT * opacity;
    std::array::from_fn(|i| {
        let sum = f32::from(under[i]) * UNIT * clear + f32::from(over[i]) * UNIT * opacity;
        (sum.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8
    })
}

/// The pixel rectangle `[x, y, width, height]` holding the ink of `l`, if any is on `frame`.
fn layer_rect(l: &DrawLayer, frame: &Frame) -> Option<[u32; 4]> {
    let mut b = ecad_draw::Bounds::EMPTY;
    for it in l.items.iter().filter(|it| !it.clear) {
        b.union(&it.bounds());
    }
    if b.is_empty() {
        return None;
    }
    // Two pixels of margin for anti-aliased edges.
    let [[x0, y0], [x1, y1]] = frame.pixel_box(&b, 2);
    let (x0, y0) = (x0.max(0), y0.max(0));
    let (x1, y1) = (x1.min(frame.width.into()), y1.min(frame.height.into()));
    (x1 > x0 && y1 > y0).then(|| [x0, y0, x1 - x0, y1 - y0].map(|v| v as u32))
}

fn paint_layer(
    pm: &mut Pixmap,
    l: &DrawLayer,
    images: &[ecad_draw::Image],
    frame: &Frame,
    to: Transform,
) {
    let ink = l.color.with_alpha(255);
    for it in &l.items {
        // A clear item is an opaque eraser (the SVG writer's black mask).
        let (c, mode) = if it.clear {
            (Color::BLACK, BlendMode::DestinationOut)
        } else {
            (color(it.color.unwrap_or(ink)), BlendMode::SourceOver)
        };
        if matches!(it.prim, Prim::Image { .. }) {
            embedded::paint(pm, &it.prim, images, &brush(c, mode), frame, to);
        } else if let Some(s) = shape(&it.prim, frame) {
            paint_with(pm, &s, &brush(c, mode), 0.0, to);
        }
    }
}

fn brush(color: Color, blend_mode: BlendMode) -> Paint<'static> {
    Paint {
        anti_alias: true,
        blend_mode,
        shader: Shader::SolidColor(color),
        ..Paint::default()
    }
}

fn color(c: Rgba) -> Color {
    let [r, g, b, a] = c.0;
    Color::from_rgba8(r, g, b, a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::PixmapPaint;

    /// Every alpha over opaque and see-through ground, beside each other and at an offset.
    #[test]
    fn laying_a_layer_over_is_drawing_its_pixmap() {
        let color = |r: u32, g: u32, b: u32, a: u32| {
            Color::from_rgba8(r as u8, g as u8, b as u8, a as u8)
                .premultiply()
                .to_color_u8()
        };
        let mut layer = Pixmap::new(256, 60).unwrap();
        for (i, p) in (0u32..).zip(layer.pixels_mut()) {
            let (a, y) = (i % 256, i / 256);
            // Rows in pairs, so that neighbours below differ and those beside are alike.
            *p = color(y / 2 * 9, 255 - y * 4, (a * y) % 256, a);
        }
        let mut ground = Pixmap::new(270, 70).unwrap();
        for (i, p) in (0u32..).zip(ground.pixels_mut()) {
            let (x, y) = (i % 270, i / 270);
            *p = color(x / 3, y * 3, 40, if y % 3 == 0 { x % 256 } else { 255 });
        }
        for alpha in [0u8, 1, 77, 128, 200, 254, 255] {
            let opacity = f32::from(alpha) / 255.0;
            let (mut ours, mut theirs) = (ground.clone(), ground.clone());
            lay_over(&mut ours, &layer, (5, 7), opacity);
            let paint = PixmapPaint {
                opacity,
                ..PixmapPaint::default()
            };
            theirs.draw_pixmap(5, 7, layer.as_ref(), &paint, Transform::identity(), None);
            assert!(ours == theirs, "opacity {alpha}");
        }
    }
}
