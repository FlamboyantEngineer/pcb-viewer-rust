//! Renders a schematic [`Sheet`] to SVG.

use std::fmt::Write as _;

use ecad_model::geometry::{
    Color, Coord, Fill, HAlign, Point, Shape, Stroke, Text, TextStyle, VAlign, mm,
    normalize_degrees,
};
use ecad_model::schematic::{
    DEFAULT_WIRE_WIDTH, LabelKind, LabelShape, NetLabel, Pin, PinDecoration, SchGraphic, Sheet,
};

use crate::writer::{self, Svg, n, shape_d, u};

/// Colors used for a schematic.
#[derive(Debug, Clone)]
pub struct SchTheme {
    /// Paper.
    pub background: String,
    /// Page border and title block.
    pub frame: String,
    /// Wires.
    pub wire: String,
    /// Buses.
    pub bus: String,
    /// Junction dots.
    pub junction: String,
    /// Symbol outlines.
    pub body: String,
    /// Symbol fill for `Fill::Background`.
    pub body_fill: String,
    /// Pins.
    pub pin: String,
    /// Pin names.
    pub pin_name: String,
    /// Pin numbers.
    pub pin_number: String,
    /// Designators.
    pub reference: String,
    /// Values and other fields.
    pub value: String,
    /// Local labels.
    pub label: String,
    /// Global and hierarchical labels.
    pub global_label: String,
    /// Free text and drawings.
    pub note: String,
    /// Hierarchical sheet symbols.
    pub sheet: String,
    /// No-connect markers.
    pub no_connect: String,
}

impl Default for SchTheme {
    fn default() -> Self {
        Self {
            background: "#f5f4ef".into(),
            frame: "#840000".into(),
            wire: "#008400".into(),
            bus: "#000084".into(),
            junction: "#008400".into(),
            body: "#840000".into(),
            body_fill: "#ffffc2".into(),
            pin: "#840000".into(),
            pin_name: "#006464".into(),
            pin_number: "#a90000".into(),
            reference: "#006464".into(),
            value: "#006464".into(),
            label: "#000000".into(),
            global_label: "#840000".into(),
            note: "#000084".into(),
            sheet: "#840084".into(),
            no_connect: "#0000c8".into(),
        }
    }
}

/// Renders one sheet to an SVG document.
pub fn render_sheet(sheet: &Sheet, theme: &SchTheme) -> String {
    let mut page = sheet.page_bbox();
    if page.is_empty() {
        page.include(Point::ZERO);
        page.include(Point::new(mm(297.0), mm(210.0)));
    }
    let mut svg = Svg::default();
    let line = u(DEFAULT_WIRE_WIDTH);
    let _ = write!(
        svg.body,
        r#"<g fill="none" stroke-linecap="round" stroke-linejoin="round" font-family="sans-serif">"#
    );

    if sheet.paper.is_some() {
        frame(&mut svg, page.min, page.max, theme, sheet);
    }

    for img in &sheet.images {
        let mut b64 = String::new();
        base64_encode(&img.data, &mut b64);
        let _ = write!(
            svg.body,
            r#"<image x="{}" y="{}" width="{}" height="{}" href="data:{};base64,{b64}" preserveAspectRatio="none"/>"#,
            n(u(img.min.x)),
            n(-u(img.max.y)),
            n(u(img.max.x - img.min.x)),
            n(u(img.max.y - img.min.y)),
            img.mime
        );
    }

    for g in &sheet.graphics {
        graphic(&mut svg, g, theme, &theme.note);
    }
    for t in &sheet.texts {
        writer::text(
            &mut svg,
            t,
            &color_or(t.style.color, &theme.note),
            r#" stroke="none""#,
        );
    }

    for s in &sheet.sheet_symbols {
        let fill = match s.fill {
            Fill::Color(c) if c.a > 0 => {
                format!(r#" fill="{}" fill-opacity="{}""#, c.hex(), n(c.opacity()))
            }
            _ => String::new(),
        };
        let _ = write!(
            svg.body,
            r#"<rect x="{}" y="{}" width="{}" height="{}" stroke="{}" stroke-width="{}"{fill}/>"#,
            n(u(s.position.x)),
            n(-u(s.position.y)),
            n(u(s.size.width)),
            n(u(s.size.height)),
            color_or(s.stroke.color, &theme.sheet),
            n(width_or(s.stroke, line))
        );
        for p in &s.pins {
            label(&mut svg, p, theme);
        }
    }

    for sym in &sheet.symbols {
        let _ = write!(
            svg.body,
            r#"<g data-ref="{}">"#,
            writer::esc(&sym.designator)
        );
        for g in &sym.graphics {
            graphic(&mut svg, g, theme, &theme.body);
        }
        for p in &sym.pins {
            pin(&mut svg, p, theme);
        }
        for f in &sym.fields {
            let color = match f.name.as_str() {
                "Reference" => &theme.reference,
                "" => &theme.body,
                _ => &theme.value,
            };
            writer::text(
                &mut svg,
                &f.text,
                &color_or(f.text.style.color, color),
                r#" stroke="none""#,
            );
        }
        svg.raw("</g>");
    }

    for w in &sheet.wires {
        polyline(
            &mut svg,
            &w.points,
            &color_or(w.stroke.color, &theme.wire),
            width_or(w.stroke, line),
        );
    }
    for w in &sheet.bus_entries {
        polyline(
            &mut svg,
            &w.points,
            &color_or(w.stroke.color, &theme.wire),
            width_or(w.stroke, line),
        );
    }
    for w in &sheet.buses {
        polyline(
            &mut svg,
            &w.points,
            &color_or(w.stroke.color, &theme.bus),
            width_or(w.stroke, line) * 2.5,
        );
    }
    for j in &sheet.junctions {
        let d = if j.diameter > 0 { u(j.diameter) } else { 0.915 };
        let _ = write!(
            svg.body,
            r#"<circle cx="{}" cy="{}" r="{}" fill="{}" stroke="none"/>"#,
            n(u(j.position.x)),
            n(-u(j.position.y)),
            n(d / 2.0),
            color_or(j.color, &theme.junction)
        );
    }
    for p in &sheet.no_connects {
        let s = mm(0.635);
        let a = writer::Svg::pt(Point::new(p.x - s, p.y - s));
        let b = writer::Svg::pt(Point::new(p.x + s, p.y + s));
        let c = writer::Svg::pt(Point::new(p.x - s, p.y + s));
        let d = writer::Svg::pt(Point::new(p.x + s, p.y - s));
        let _ = write!(
            svg.body,
            r#"<path d="M{a}L{b}M{c}L{d}" stroke="{}" stroke-width="{}"/>"#,
            theme.no_connect,
            n(line)
        );
    }
    for l in &sheet.labels {
        label(&mut svg, l, theme);
    }
    svg.raw("</g>");
    svg.finish(page.min, page.max, Some(&theme.background))
}

fn color_or(c: Option<Color>, default: &str) -> String {
    c.map_or_else(|| default.to_owned(), |c| c.hex())
}

fn width_or(s: Stroke, default: f64) -> f64 {
    if s.width > 0 { u(s.width) } else { default }
}

fn polyline(svg: &mut Svg, pts: &[Point], color: &str, width: f64) {
    if pts.len() < 2 {
        return;
    }
    let d = shape_d(&Shape::Polyline {
        points: pts.to_vec(),
    });
    let _ = write!(
        svg.body,
        r#"<path d="{d}" stroke="{color}" stroke-width="{}"/>"#,
        n(width)
    );
}

fn graphic(svg: &mut Svg, g: &SchGraphic, theme: &SchTheme, default: &str) {
    let stroke_color = color_or(g.stroke.color, default);
    let width = width_or(g.stroke, u(DEFAULT_WIRE_WIDTH) * 0.85);
    let fill = match g.fill {
        Fill::None => "none".to_owned(),
        Fill::Outline => stroke_color.clone(),
        Fill::Background => theme.body_fill.clone(),
        Fill::Color(c) => {
            if c.a == 0 {
                "none".to_owned()
            } else {
                c.hex()
            }
        }
    };
    let dash = writer::dash_array(g.stroke.dash, width);
    let _ = write!(
        svg.body,
        r#"<path d="{}" stroke="{stroke_color}" stroke-width="{}" fill="{fill}" fill-rule="evenodd"{dash}/>"#,
        shape_d(&g.shape),
        n(width)
    );
}

fn pin(svg: &mut Svg, p: &Pin, theme: &SchTheme) {
    if p.hidden {
        return;
    }
    let color = color_or(p.color, &theme.pin);
    let end = p.body_end();
    let line = u(DEFAULT_WIRE_WIDTH) * 0.85;
    let (sin, cos) = p.direction.to_radians().sin_cos();
    let along = |from: Point, d: Coord| {
        Point::from_f64(
            from.x as f64 + d as f64 * cos,
            from.y as f64 + d as f64 * sin,
        )
    };
    let side = |from: Point, d: Coord| {
        Point::from_f64(
            from.x as f64 - d as f64 * sin,
            from.y as f64 + d as f64 * cos,
        )
    };
    let bubble = mm(0.635);
    let inverted = matches!(
        p.decoration,
        PinDecoration::Inverted | PinDecoration::InvertedClock
    );
    let line_end = if inverted {
        along(end, -2 * bubble)
    } else {
        end
    };
    let _ = write!(
        svg.body,
        r#"<path d="M{}L{}" stroke="{color}" stroke-width="{}"/>"#,
        writer::Svg::pt(p.position),
        writer::Svg::pt(line_end),
        n(line)
    );
    if inverted {
        let c = along(end, -bubble);
        let _ = write!(
            svg.body,
            r#"<circle cx="{}" cy="{}" r="{}" stroke="{color}" stroke-width="{}"/>"#,
            n(u(c.x)),
            n(-u(c.y)),
            n(u(bubble)),
            n(line)
        );
    }
    if matches!(
        p.decoration,
        PinDecoration::Clock | PinDecoration::InvertedClock | PinDecoration::FallingEdgeClock
    ) {
        let k = mm(0.635);
        let a = side(end, k);
        let b = along(end, k);
        let c = side(end, -k);
        let _ = write!(
            svg.body,
            r#"<path d="M{}L{}L{}" stroke="{color}" stroke-width="{}"/>"#,
            writer::Svg::pt(a),
            writer::Svg::pt(b),
            writer::Svg::pt(c),
            n(line)
        );
    }

    // Text runs along the pin; vertical pins get vertical text.
    let dir = normalize_degrees(p.direction);
    let vertical = (dir - 90.0).abs() < 1.0 || (dir - 270.0).abs() < 1.0;
    let rotation = if vertical { 90.0 } else { 0.0 };
    // "Forward" is the direction text reads after the readability flip: +X, or +Y when vertical.
    let toward_body_is_forward = if vertical {
        (dir - 90.0).abs() < 1.0
    } else {
        !(90.0..=270.0).contains(&dir)
    };
    let gap = mm(0.25);
    let show_name = p.show_name && !p.name.is_empty() && p.name != "~";
    if show_name {
        let (position, h, v) = if p.name_offset > 0 {
            let pos = along(end, p.name_offset);
            let h = if toward_body_is_forward {
                HAlign::Left
            } else {
                HAlign::Right
            };
            (pos, h, VAlign::Middle)
        } else {
            let mid = along(p.position, p.length / 2);
            (
                side_offset(mid, vertical, gap),
                HAlign::Center,
                VAlign::Bottom,
            )
        };
        let t = pin_text(&p.name, position, rotation, p.name_size, h, v);
        writer::text(svg, &t, &theme.pin_name, r#" stroke="none""#);
    }
    if p.show_number && !p.number.is_empty() {
        let mid = along(p.position, p.length / 2);
        let (pos, v) = if p.name_offset > 0 || !show_name {
            (side_offset(mid, vertical, gap), VAlign::Bottom)
        } else {
            (side_offset(mid, vertical, -gap), VAlign::Top)
        };
        let t = pin_text(&p.number, pos, rotation, p.number_size, HAlign::Center, v);
        writer::text(svg, &t, &theme.pin_number, r#" stroke="none""#);
    }
}

/// Moves a point to the "above" side of a pin line: +Y for horizontal pins, -X for vertical.
fn side_offset(p: Point, vertical: bool, d: Coord) -> Point {
    if vertical {
        Point::new(p.x - d, p.y)
    } else {
        Point::new(p.x, p.y + d)
    }
}

fn pin_text(s: &str, position: Point, rotation: f64, height: Coord, h: HAlign, v: VAlign) -> Text {
    Text {
        text: s.to_owned(),
        position,
        rotation,
        style: TextStyle {
            height,
            h_align: h,
            v_align: v,
            ..TextStyle::default()
        },
        visible: true,
    }
}

fn label(svg: &mut Svg, l: &NetLabel, theme: &SchTheme) {
    for g in &l.graphics {
        graphic(svg, g, theme, &theme.body);
    }
    if !l.text.visible {
        return;
    }
    let color = match l.kind {
        LabelKind::Local | LabelKind::Power => &theme.label,
        LabelKind::SheetPin => &theme.sheet,
        _ => &theme.global_label,
    };
    let color = color_or(l.text.style.color, color);
    if let Some(t) = l.artwork_text() {
        writer::text(svg, &t, &color, r#" stroke="none""#);
        return;
    }
    let has_outline = !matches!(l.shape, LabelShape::None)
        && l.kind != LabelKind::Local
        && l.kind != LabelKind::Power;
    if !has_outline {
        writer::text(svg, &l.text, &color, r#" stroke="none""#);
        return;
    }
    // A port outline: a box from the connection point along the text direction, with an
    // arrow nose on the input or output side.
    let h = l.text.style.height;
    let chars = l.text.text.chars().count() as f64;
    let len = l
        .length
        .unwrap_or_else(|| (chars * h as f64 * 0.95).round() as Coord + h);
    let half = (h as f64 * 0.75).round() as Coord;
    let nose = half;
    let base = l.text.position;
    // The model stores the direction the label extends from its connection point.
    let dir = normalize_degrees(l.text.rotation);
    let local = |x: Coord, y: Coord| Point::new(base.x + x, base.y + y).rotated(base, dir);
    let (start_nose, end_nose) = match l.shape {
        LabelShape::Input => (true, false),
        LabelShape::Output => (false, true),
        LabelShape::Bidirectional | LabelShape::TriState => (true, true),
        _ => (false, false),
    };
    let x0 = 0;
    let x1 = if l.length.is_some() {
        len - if end_nose { nose } else { 0 }
    } else {
        len + if start_nose { nose } else { 0 }
    };
    let mut pts = Vec::new();
    if start_nose {
        pts.push(local(x0, 0));
        pts.push(local(x0 + nose, half));
    } else {
        pts.push(local(x0, half));
    }
    if end_nose {
        pts.push(local(x1, half));
        pts.push(local(x1 + nose, 0));
        pts.push(local(x1, -half));
    } else {
        pts.push(local(x1, half));
        pts.push(local(x1, -half));
    }
    if start_nose {
        pts.push(local(x0 + nose, -half));
    } else {
        pts.push(local(x0, -half));
    }
    let mut d = String::new();
    for (i, p) in pts.iter().enumerate() {
        let _ = write!(
            d,
            "{}{}",
            if i == 0 { 'M' } else { 'L' },
            writer::Svg::pt(*p)
        );
    }
    d.push('Z');
    let _ = write!(
        svg.body,
        r#"<path d="{d}" stroke="{color}" stroke-width="{}"/>"#,
        n(u(DEFAULT_WIRE_WIDTH) * 0.85)
    );
    let text_start = if start_nose { nose + h / 3 } else { h / 2 };
    let mut t = l.text.clone();
    t.position = local(text_start, 0);
    t.rotation = dir;
    t.style.h_align = HAlign::Left;
    t.style.v_align = VAlign::Middle;
    writer::text(svg, &t, &color, r#" stroke="none""#);
}

fn frame(svg: &mut Svg, min: Point, max: Point, theme: &SchTheme, sheet: &Sheet) {
    let m = mm(10.0);
    let inner_min = Point::new(min.x + m, min.y + m);
    let inner_max = Point::new(max.x - m, max.y - m);
    let _ = write!(
        svg.body,
        r#"<rect x="{}" y="{}" width="{}" height="{}" stroke="{}" stroke-width="0.15"/>"#,
        n(u(inner_min.x)),
        n(-u(inner_max.y)),
        n(u(inner_max.x - inner_min.x)),
        n(u(inner_max.y - inner_min.y)),
        theme.frame
    );
    // Title block in the lower-right corner.
    let w = mm(110.0);
    let h = mm(32.0);
    let tb_min = Point::new(inner_max.x - w, inner_min.y);
    let _ = write!(
        svg.body,
        r#"<rect x="{}" y="{}" width="{}" height="{}" stroke="{}" stroke-width="0.15"/>"#,
        n(u(tb_min.x)),
        n(-u(tb_min.y + h)),
        n(u(w)),
        n(u(h)),
        theme.frame
    );
    let rows = [
        ("Title", sheet.title_block.get("title")),
        ("Rev", sheet.title_block.get("rev")),
        ("Date", sheet.title_block.get("date")),
        ("Company", sheet.title_block.get("company")),
    ];
    for (i, (k, v)) in rows.iter().enumerate() {
        let t = Text {
            text: format!("{k}: {}", v.map_or("", String::as_str)),
            position: Point::new(
                tb_min.x + mm(2.0),
                tb_min.y + h - mm(6.0) - mm(7.0) * i as Coord,
            ),
            rotation: 0.0,
            style: TextStyle {
                height: mm(if i == 0 { 2.0 } else { 1.5 }),
                ..TextStyle::default()
            },
            visible: true,
        };
        writer::text(svg, &t, &theme.frame, r#" stroke="none""#);
    }
}

fn base64_encode(data: &[u8], out: &mut String) {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let v = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(v >> 18) as usize & 63] as char);
        out.push(T[(v >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(v >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[v as usize & 63] as char
        } else {
            '='
        });
    }
}
