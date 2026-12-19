//! Styled board images painted straight from the display list with tiny-skia, the same
//! picture the SVG writer describes, without writing and parsing an SVG document.

use ecad_draw::{DrawLayer, Drawing, Item, Prim, Pt, Rgba, TextFont};
use resvg::tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint,
    Stroke, Transform,
};

use crate::Frame;
use crate::raster::Image;

/// Whether every shown layer can be painted here. Embedded pictures and outline-font text
/// need the SVG renderer (image decoding and font shaping); board drawings rarely have them.
pub(crate) fn supported(d: &Drawing) -> bool {
    d.layers
        .iter()
        .flat_map(|l| &l.items)
        .all(|it| match &it.prim {
            Prim::Image { .. } => false,
            Prim::Text { font, .. } => matches!(font, TextFont::Stroke),
            _ => true,
        })
}

/// `d` on `frame`'s pixels, as `ecad_svg::render_drawing` draws it: the background, the
/// substrate, then each layer composited at its own opacity. Within a layer, items paint
/// over each other in order and each clear item erases what the layer drew before it.
pub(crate) fn render(d: &Drawing, frame: &Frame) -> Option<Image> {
    let mut canvas = Pixmap::new(frame.width, frame.height)?;
    canvas.fill(color(d.background));
    for (rings, c) in d.substrate.iter().chain(&d.substrate_regions) {
        if let Some(p) = rings_path(rings, frame, true) {
            fill(
                &mut canvas,
                &p,
                Transform::identity(),
                color(*c),
                BlendMode::SourceOver,
            );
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
        paint_layer(&mut layer, l, frame, to);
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

fn paint_layer(pm: &mut Pixmap, l: &DrawLayer, frame: &Frame, to: Transform) {
    let ink = l.color.with_alpha(255);
    for it in &l.items {
        // A clear item is an opaque eraser (the SVG writer's black mask).
        let (c, mode) = if it.clear {
            (Color::BLACK, BlendMode::DestinationOut)
        } else {
            (color(it.color.unwrap_or(ink)), BlendMode::SourceOver)
        };
        item(pm, it, frame, to, c, mode);
    }
}

fn item(pm: &mut Pixmap, it: &Item, frame: &Frame, to: Transform, c: Color, mode: BlendMode) {
    let s = frame.px_per_mm;
    match &it.prim {
        Prim::Fill { rings } => {
            if let Some(p) = rings_path(rings, frame, true) {
                fill(pm, &p, to, c, mode);
            }
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => {
            if let Some(p) = rings_path(std::slice::from_ref(points), frame, *closed) {
                stroke(pm, &p, to, width * s, c, mode);
            }
        }
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            let [x, y] = frame.to_px(*center);
            if let Some(p) = PathBuilder::from_circle(x, y, (radius * s).max(1e-3)) {
                if *width > 0.0 {
                    stroke(pm, &p, to, width * s, c, mode);
                } else {
                    fill(pm, &p, to, c, mode);
                }
            }
        }
        Prim::Text { .. } => {
            // All strokes of a text in one path, so translucent ink is not doubled where
            // strokes meet.
            if let Some(t) = it.prim.stroke_text()
                && let Some(p) = rings_path(&t.strokes, frame, false)
            {
                stroke(pm, &p, to, t.pen * s, c, mode);
            }
        }
        Prim::Image { .. } => {}
    }
}

/// One path of every ring (or polyline) with at least one point, in pixels.
fn rings_path(rings: &[Vec<Pt>], frame: &Frame, close: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for r in rings.iter().filter(|r| !r.is_empty()) {
        if !r.iter().flatten().all(|v| v.is_finite()) {
            continue;
        }
        for (i, p) in r.iter().enumerate() {
            let [x, y] = frame.to_px(*p);
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if r.len() == 1 {
            // A dot: a zero-length stroke still gets its round caps.
            let [x, y] = frame.to_px(r[0]);
            pb.line_to(x + 1e-3, y);
        }
        if close && r.len() >= 3 {
            pb.close();
        }
    }
    pb.finish()
}

fn fill(pm: &mut Pixmap, p: &Path, to: Transform, c: Color, mode: BlendMode) {
    let paint = Paint {
        anti_alias: true,
        blend_mode: mode,
        shader: resvg::tiny_skia::Shader::SolidColor(c),
        ..Paint::default()
    };
    pm.fill_path(p, &paint, FillRule::EvenOdd, to, None);
}

fn stroke(pm: &mut Pixmap, p: &Path, to: Transform, width: f32, c: Color, mode: BlendMode) {
    if !(width.is_finite() && width > 0.0) {
        return;
    }
    let paint = Paint {
        anti_alias: true,
        blend_mode: mode,
        shader: resvg::tiny_skia::Shader::SolidColor(c),
        ..Paint::default()
    };
    let stroke = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pm.stroke_path(p, &paint, &stroke, to, None);
}

fn color(c: Rgba) -> Color {
    let [r, g, b, a] = c.0;
    Color::from_rgba8(r, g, b, a)
}
