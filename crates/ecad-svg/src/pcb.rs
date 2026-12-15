//! Renders a [`Board`] to SVG as seen from the top or the bottom.

use std::fmt::Write as _;

use ecad_model::Board;
use ecad_model::board::{Pad, PadCopper, PadShape};
use ecad_model::geometry::{BBox, Contour, Coord, Point, Shape};
use ecad_model::layer::{Layer, Side};

use crate::writer::{self, Svg, contour_d, n, shape_d, u};

/// Which way the board is viewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    /// From above, top layers in front.
    #[default]
    Top,
    /// From below, mirrored, bottom layers in front.
    Bottom,
}

/// What to draw.
#[derive(Debug, Clone)]
pub struct PcbOptions {
    /// Viewing side.
    pub view: View,
    /// Layers to draw. `None` draws copper, silkscreen and the board edge.
    pub layers: Option<Vec<Layer>>,
    /// Margin around the board, in nanometres.
    pub margin: Coord,
    /// Page background color.
    pub background: String,
    /// Draw drill holes.
    pub holes: bool,
    /// Opacity of copper layers that are not the front layer.
    pub back_copper_opacity: f64,
}

impl Default for PcbOptions {
    fn default() -> Self {
        Self {
            view: View::Top,
            layers: None,
            margin: 2_000_000,
            background: "#001023".into(),
            holes: true,
            back_copper_opacity: 0.55,
        }
    }
}

/// Display color of a layer, after KiCad's default palette.
pub fn layer_color(layer: Layer) -> &'static str {
    match layer {
        Layer::Copper(0) => "#c83434",
        Layer::Copper(u8::MAX) => "#4d7fc4",
        Layer::Copper(n) => [
            "#7fc87f", "#ce7d2c", "#4fcbcb", "#db628b", "#a7a5c6", "#28cccc",
        ][(n as usize - 1) % 6],
        Layer::Silkscreen(Side::Top) => "#f2eda1",
        Layer::Silkscreen(Side::Bottom) => "#e8b2a7",
        Layer::SolderMask(Side::Top) => "#d864ff",
        Layer::SolderMask(Side::Bottom) => "#02ffee",
        Layer::SolderPaste(_) => "#b4a0a0",
        Layer::Adhesive(_) => "#848484",
        Layer::Courtyard(Side::Top) => "#ff26e2",
        Layer::Courtyard(Side::Bottom) => "#26e9ff",
        Layer::Fabrication(Side::Top) => "#afafaf",
        Layer::Fabrication(Side::Bottom) => "#585d84",
        Layer::BoardOutline => "#d0d2cd",
        Layer::Mechanical(_) => "#c2c200",
        Layer::User(_) => "#c2c2c2",
        Layer::KeepOut => "#ff4040",
        Layer::Drill => "#e3b72e",
    }
}

/// Renders the board to an SVG document.
pub fn render_board(board: &Board, options: &PcbOptions) -> String {
    let front = match options.view {
        View::Top => Side::Top,
        View::Bottom => Side::Bottom,
    };
    let layers = draw_order(board, options, front);

    let mut bbox = board.bbox();
    if bbox.is_empty() {
        bbox = BBox {
            min: Point::ZERO,
            max: Point::new(10_000_000, 10_000_000),
        };
    }
    let min = Point::new(bbox.min.x - options.margin, bbox.min.y - options.margin);
    let max = Point::new(bbox.max.x + options.margin, bbox.max.y + options.margin);

    let mut svg = Svg::default();
    if options.view == View::Bottom {
        // Mirror about the board's vertical center line.
        let cx = u(min.x + max.x);
        svg.open_group(&format!(
            r#"transform="translate({} 0) scale(-1 1)""#,
            n(cx)
        ));
    }

    // Board substrate.
    if !board.outlines.is_empty() {
        let mut d = String::new();
        for o in &board.outlines {
            d.push_str(&contour_d(o));
        }
        for c in &board.cutouts {
            d.push_str(&contour_d(c));
        }
        let _ = write!(
            svg.body,
            r##"<path d="{d}" fill="#0b2a1a" fill-rule="evenodd"/>"##
        );
    }

    for layer in &layers {
        let color = layer_color(*layer);
        let opacity = if layer.is_copper() && layer.side() != Some(front) {
            options.back_copper_opacity
        } else {
            1.0
        };
        svg.open_group(&format!(
            r#"data-layer="{}" opacity="{}""#,
            layer.key(),
            n(opacity)
        ));
        draw_layer(&mut svg, board, *layer, color);
        svg.close_group();
    }

    if options.holes {
        svg.open_group(r##"data-layer="holes" fill="#1a1a1a""##);
        for p in &board.pads {
            if let Some(d) = &p.drill {
                hole(&mut svg, p.position, p.rotation, d);
            }
        }
        for v in &board.vias {
            let _ = write!(
                svg.body,
                r#"<circle cx="{}" cy="{}" r="{}"/>"#,
                n(u(v.position.x)),
                n(-u(v.position.y)),
                n(u(v.drill) / 2.0)
            );
        }
        for h in &board.holes {
            hole(&mut svg, h.position, h.rotation, &h.drill);
        }
        svg.close_group();
    }

    if options.view == View::Bottom {
        svg.close_group();
    }
    svg.finish(min, max, Some(&options.background))
}

fn draw_order(board: &Board, options: &PcbOptions, front: Side) -> Vec<Layer> {
    let back = front.flipped();
    let mut copper = board.copper_layers();
    if front == Side::Top {
        copper.reverse();
    }
    let mut order: Vec<Layer> = Vec::new();
    order.push(Layer::Silkscreen(back));
    order.push(Layer::Fabrication(back));
    order.extend(copper);
    order.extend([
        Layer::Fabrication(front),
        Layer::Courtyard(front),
        Layer::Silkscreen(front),
        Layer::User(0),
        Layer::User(1),
        Layer::BoardOutline,
    ]);
    match &options.layers {
        Some(wanted) => {
            let mut v: Vec<Layer> = order.into_iter().filter(|l| wanted.contains(l)).collect();
            for l in wanted {
                if !v.contains(l) {
                    v.push(*l);
                }
            }
            v
        }
        None => order
            .into_iter()
            .filter(|l| l.is_copper() || matches!(l, Layer::Silkscreen(_) | Layer::BoardOutline))
            .collect(),
    }
}

fn draw_layer(svg: &mut Svg, board: &Board, layer: Layer, color: &str) {
    let start = svg.body.len();
    for z in board
        .zones
        .iter()
        .filter(|z| z.layer == layer && !z.keepout)
    {
        let mut d = String::new();
        for p in &z.fill {
            d.push_str(&writer::polygon_d(p));
        }
        if !d.is_empty() {
            let _ = write!(
                svg.body,
                r#"<path d="{d}" fill="{color}" fill-rule="evenodd" opacity="0.8"/>"#
            );
        }
    }
    for t in board.tracks.iter().filter(|t| t.layer == layer) {
        let _ = write!(
            svg.body,
            r#"<path d="{}" fill="none" stroke="{color}" stroke-width="{}" stroke-linecap="round"/>"#,
            shape_d(&t.shape),
            n(u(t.width))
        );
    }
    for (gi, g) in board
        .graphics
        .iter()
        .enumerate()
        .filter(|(_, g)| g.layer == layer)
    {
        if g.clear {
            // Clear polarity erases everything drawn so far on this layer.
            let before = svg.body.split_off(start);
            let w = n(u(g.stroke.width.max(0)));
            let fill = if g.filled && writer::is_closed(&g.shape) {
                "black"
            } else {
                "none"
            };
            let _ = write!(
                svg.body,
                r#"<mask id="clear{gi}" maskUnits="userSpaceOnUse" x="-100000" y="-100000" width="200000" height="200000"><rect x="-100000" y="-100000" width="200000" height="200000" fill="white"/><path d="{}" fill="{fill}" fill-rule="evenodd" stroke="black" stroke-width="{w}" stroke-linecap="round" stroke-linejoin="round"/></mask><g mask="url(#clear{gi})">{before}</g>"#,
                shape_d(&g.shape)
            );
            continue;
        }
        let width = if g.stroke.width > 0 {
            u(g.stroke.width)
        } else {
            0.05
        };
        let fill = if g.filled && writer::is_closed(&g.shape) {
            color
        } else {
            "none"
        };
        let _ = write!(
            svg.body,
            r#"<path d="{}" fill="{fill}" fill-rule="evenodd" stroke="{color}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            shape_d(&g.shape),
            n(width)
        );
    }
    if layer.is_copper() {
        for p in &board.pads {
            if let Some(c) = p.copper_on(layer) {
                pad(svg, p, &c, color);
            }
        }
        for v in board.vias.iter().filter(|v| v.span.contains(layer)) {
            let _ = write!(
                svg.body,
                r#"<circle cx="{}" cy="{}" r="{}" fill="{color}"/>"#,
                n(u(v.position.x)),
                n(-u(v.position.y)),
                n(u(v.diameter) / 2.0)
            );
        }
    }
    for t in board.texts.iter().filter(|t| t.layer == layer) {
        let stroke_width = if t.text.style.thickness > 0 {
            u(t.text.style.thickness) * 0.4
        } else {
            0.0
        };
        let extra = if stroke_width > 0.0 {
            format!(
                r#" stroke="{color}" stroke-width="{}" font-family="sans-serif""#,
                n(stroke_width)
            )
        } else {
            r#" font-family="sans-serif""#.to_owned()
        };
        writer::text(svg, &t.text, color, &extra);
    }
}

/// Path data for pad copper in the pad's own frame (centered at the origin, unrotated).
pub fn pad_copper_d(c: &PadCopper) -> String {
    let (w, h) = (c.size.width, c.size.height);
    let min = Point::new(-w / 2 + c.offset.x, -h / 2 + c.offset.y);
    let max = Point::new(w / 2 + c.offset.x, h / 2 + c.offset.y);
    match &c.shape {
        PadShape::Circle => contour_d(&Contour::circle(c.offset, w.max(h) / 2)),
        PadShape::Rect => contour_d(&Contour::rect(min, max)),
        PadShape::Oval => writer::rounded_rect_d(min, max, w.min(h) / 2),
        PadShape::RoundRect { corner_radius } => writer::rounded_rect_d(min, max, *corner_radius),
        PadShape::Chamfered { chamfer, corners } => {
            let k = *chamfer;
            let [tl, tr, bl, br] = *corners;
            let mut pts = Vec::new();
            // Corners go counter-clockwise from bottom-left; "top" is +Y in the model.
            let corner = |pts: &mut Vec<Point>, p: Point, cut: bool, a: Point, b: Point| {
                if cut {
                    pts.push(a);
                    pts.push(b);
                } else {
                    pts.push(p);
                }
            };
            corner(
                &mut pts,
                min,
                bl,
                Point::new(min.x, min.y + k),
                Point::new(min.x + k, min.y),
            );
            corner(
                &mut pts,
                Point::new(max.x, min.y),
                br,
                Point::new(max.x - k, min.y),
                Point::new(max.x, min.y + k),
            );
            corner(
                &mut pts,
                max,
                tr,
                Point::new(max.x, max.y - k),
                Point::new(max.x - k, max.y),
            );
            corner(
                &mut pts,
                Point::new(min.x, max.y),
                tl,
                Point::new(min.x + k, max.y),
                Point::new(min.x, max.y - k),
            );
            contour_d(&Contour::from_points(&pts))
        }
        PadShape::Octagon => {
            let k = (w.min(h) as f64 * 0.2929).round() as Coord;
            contour_d(&Contour::from_points(&[
                Point::new(min.x + k, min.y),
                Point::new(max.x - k, min.y),
                Point::new(max.x, min.y + k),
                Point::new(max.x, max.y - k),
                Point::new(max.x - k, max.y),
                Point::new(min.x + k, max.y),
                Point::new(min.x, max.y - k),
                Point::new(min.x, min.y + k),
            ]))
        }
        PadShape::Trapezoid { delta } => {
            let (dx, dy) = (delta.width / 2, delta.height / 2);
            contour_d(&Contour::from_points(&[
                Point::new(min.x - dy, min.y + dx),
                Point::new(max.x + dy, min.y - dx),
                Point::new(max.x - dy, max.y + dx),
                Point::new(min.x + dy, max.y - dx),
            ]))
        }
        PadShape::Custom { polygons } => polygons.iter().map(writer::polygon_d).collect(),
    }
}

fn pad(svg: &mut Svg, p: &Pad, c: &PadCopper, color: &str) {
    let _ = write!(
        svg.body,
        r#"<path d="{}" fill="{color}" transform="translate({} {}) rotate({})"/>"#,
        pad_copper_d(c),
        n(u(p.position.x)),
        n(-u(p.position.y)),
        n(-p.rotation)
    );
}

fn hole(svg: &mut Svg, position: Point, rotation: f64, d: &ecad_model::board::Drill) {
    let center = d.offset;
    let shape = match d.slot_length {
        Some(len) if len > d.diameter => {
            let half = (len - d.diameter) / 2;
            let a = Point::new(center.x - half, center.y).rotated(center, d.slot_rotation);
            let b = Point::new(center.x + half, center.y).rotated(center, d.slot_rotation);
            let _ = write!(
                svg.body,
                r##"<path d="M{}L{}" stroke="#1a1a1a" stroke-width="{}" stroke-linecap="round" transform="translate({} {}) rotate({})"/>"##,
                crate::writer::Svg::pt(a),
                crate::writer::Svg::pt(b),
                n(u(d.diameter)),
                n(u(position.x)),
                n(-u(position.y)),
                n(-rotation)
            );
            return;
        }
        _ => Shape::Circle {
            center,
            radius: d.diameter / 2,
        },
    };
    let _ = write!(
        svg.body,
        r#"<path d="{}" transform="translate({} {}) rotate({})"/>"#,
        shape_d(&shape),
        n(u(position.x)),
        n(-u(position.y)),
        n(-rotation)
    );
}
