//! Styled board images painted straight from the display list with tiny-skia, the same
//! picture the SVG writer describes, without writing and parsing an SVG document.

use ecad_draw::{DrawLayer, Drawing, Prim, Rgba};
use tiny_skia::{BlendMode, Color, Paint, Pixmap, PixmapPaint, Shader, Transform};

use crate::Frame;
use crate::embedded;
use crate::raster::{Image, Shape, paint_with, rings_path, shape};

/// `d` on `frame`'s pixels, as `ecad_svg::render_drawing` draws it: the background, the
/// substrate, then each layer composited at its own opacity. Within a layer, items paint
/// over each other in order and each clear item erases what the layer drew before it.
/// `images` are the embedded pictures its items name.
pub(crate) fn render(d: &Drawing, images: &[ecad_draw::Image], frame: &Frame) -> Option<Image> {
    let mut canvas = Pixmap::new(frame.width, frame.height)?;
    canvas.fill(color(d.background));
    for (rings, c) in d.substrate.iter().chain(&d.substrate_regions) {
        if let Some(s) = rings_path(rings, frame, true).map(Shape::Fill) {
            let brush = brush(color(*c), BlendMode::SourceOver);
            paint_with(&mut canvas, &s, &brush, 0.0, Transform::identity());
        }
    }
    for l in &d.layers {
        // Paint and composite only the pixels the layer can touch: most layers of a board
        // cover a small part of it.
        let Some((x, y, w, h)) = layer_rect(l, frame) else {
            continue;
        };
        let Some(mut layer) = Pixmap::new(w, h) else {
            continue;
        };
        let to = Transform::from_translate(-(x as f32), -(y as f32));
        paint_layer(&mut layer, l, images, frame, to);
        canvas.draw_pixmap(
            x,
            y,
            layer.as_ref(),
            &PixmapPaint {
                opacity: f32::from(l.color.0[3]) / 255.0,
                ..PixmapPaint::default()
            },
            Transform::identity(),
            None,
        );
    }
    Some(Image::from_pixmap(&canvas))
}

/// The pixel rectangle `(x, y, width, height)` holding the ink of `l`, if any is on `frame`.
fn layer_rect(l: &DrawLayer, frame: &Frame) -> Option<(i32, i32, u32, u32)> {
    let mut b = ecad_draw::Bounds::EMPTY;
    for it in l.items.iter().filter(|it| !it.clear) {
        b.union(&it.bounds());
    }
    if b.is_empty() {
        return None;
    }
    let (p, q) = (frame.to_px(b.min), frame.to_px(b.max));
    // Two pixels of margin for anti-aliased edges.
    let x0 = (p[0].min(q[0]).floor() - 2.0).max(0.0);
    let y0 = (p[1].min(q[1]).floor() - 2.0).max(0.0);
    let x1 = (p[0].max(q[0]).ceil() + 2.0).min(frame.width as f32);
    let y1 = (p[1].max(q[1]).ceil() + 2.0).min(frame.height as f32);
    (x1 > x0 && y1 > y0).then_some((x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32))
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
