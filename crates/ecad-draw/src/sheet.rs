//! Schematic sheets as display lists.

use ecad_model::geometry::{
    Color, Coord, Fill, HAlign, Point, Shape, Stroke, Text, VAlign, mm, normalize_degrees,
};
use ecad_model::schematic::{
    DEFAULT_WIRE_WIDTH, LabelKind, LabelShape, NetLabel, Pin, PinDecoration, SchGraphic, Sheet,
};

use crate::board::readable;
use crate::{
    Anchor, Bounds, DrawLayer, Drawing, Image, Item, LayerKind, Owner, Prim, Rgba, len, pt,
    shape_prims,
};

/// Colours of a schematic.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetTheme {
    /// Paper.
    pub background: Rgba,
    /// Page border and title block.
    pub frame: Rgba,
    /// Wires.
    pub wire: Rgba,
    /// Buses.
    pub bus: Rgba,
    /// Junction dots.
    pub junction: Rgba,
    /// Symbol outlines.
    pub body: Rgba,
    /// Symbol fill for `Fill::Background`.
    pub body_fill: Rgba,
    /// Pins.
    pub pin: Rgba,
    /// Pin names.
    pub pin_name: Rgba,
    /// Pin numbers.
    pub pin_number: Rgba,
    /// Designators.
    pub reference: Rgba,
    /// Values and other fields.
    pub value: Rgba,
    /// Local labels.
    pub label: Rgba,
    /// Global and hierarchical labels.
    pub global_label: Rgba,
    /// Free text and drawings.
    pub note: Rgba,
    /// Hierarchical sheet symbols.
    pub sheet: Rgba,
    /// No-connect markers.
    pub no_connect: Rgba,
}

impl SheetTheme {
    /// KiCad's classic light schematic colours.
    pub fn light() -> Self {
        Self {
            background: Rgba::hex(0xf5_f4ef),
            frame: Rgba::hex(0x84_0000),
            wire: Rgba::hex(0x00_8400),
            bus: Rgba::hex(0x00_0084),
            junction: Rgba::hex(0x00_8400),
            body: Rgba::hex(0x84_0000),
            body_fill: Rgba::hex(0xff_ffc2),
            pin: Rgba::hex(0x84_0000),
            pin_name: Rgba::hex(0x00_6464),
            pin_number: Rgba::hex(0xa9_0000),
            reference: Rgba::hex(0x00_6464),
            value: Rgba::hex(0x00_6464),
            label: Rgba::hex(0x00_0000),
            global_label: Rgba::hex(0x84_0000),
            note: Rgba::hex(0x00_0084),
            sheet: Rgba::hex(0x84_0084),
            no_connect: Rgba::hex(0x00_00c8),
        }
    }

    /// A dark schematic theme.
    pub fn dark() -> Self {
        Self {
            background: Rgba::hex(0x1c_1c1f),
            frame: Rgba::hex(0x9a_6b6b),
            wire: Rgba::hex(0x4f_c26b),
            bus: Rgba::hex(0x6b_8ce8),
            junction: Rgba::hex(0x4f_c26b),
            body: Rgba::hex(0xd0_8a6a),
            body_fill: Rgba::hex(0x33_3026),
            pin: Rgba::hex(0xd0_8a6a),
            pin_name: Rgba::hex(0x6c_d0d0),
            pin_number: Rgba::hex(0xe0_7a7a),
            reference: Rgba::hex(0x6c_d0d0),
            value: Rgba::hex(0x6c_d0d0),
            label: Rgba::hex(0xe8_e8e8),
            global_label: Rgba::hex(0xe0_9a7a),
            note: Rgba::hex(0x8c_a8ff),
            sheet: Rgba::hex(0xd0_7ad0),
            no_connect: Rgba::hex(0x7a_8cff),
        }
    }
}

impl Default for SheetTheme {
    fn default() -> Self {
        Self::light()
    }
}

struct B<'a> {
    theme: &'a SheetTheme,
    items: Vec<Item>,
}

fn col(c: Option<Color>, d: Rgba) -> Rgba {
    c.map_or(d, Rgba::from)
}

fn width_or(s: Stroke, d: f32) -> f32 {
    if s.width > 0 { len(s.width) } else { d }
}

const LINE: f32 = 0.1524;

impl B<'_> {
    fn push(&mut self, prim: Prim, color: Rgba, owner: Option<Owner>) {
        self.items
            .push(Item::new(prim).color(Some(color)).owner(owner));
    }

    fn text(&mut self, t: &Text, color: Rgba, owner: Option<Owner>) {
        if !t.visible || t.text.is_empty() {
            return;
        }
        let (rotation, anchor) = readable(
            t.rotation,
            Anchor {
                h: t.style.h_align,
                v: t.style.v_align,
            },
        );
        self.push(
            Prim::Text {
                text: t.text.clone(),
                position: pt(t.position),
                height: len(t.style.height),
                rotation,
                anchor,
                mirrored: false,
                bold: t.style.bold,
            },
            color,
            owner,
        );
    }

    fn graphic(&mut self, g: &SchGraphic, default: Rgba, owner: Option<Owner>) {
        let stroke = col(g.stroke.color, default);
        let width = width_or(g.stroke, LINE * 0.85);
        let fill = match g.fill {
            Fill::Color(c) if c.a > 0 => Some(Rgba::from(c)),
            Fill::None | Fill::Color(_) => None,
            Fill::Outline => Some(stroke),
            Fill::Background => Some(self.theme.body_fill),
        };
        if let Some(f) = fill {
            for p in shape_prims(&g.shape, 0.0, true) {
                if matches!(p, Prim::Fill { .. } | Prim::Circle { .. }) {
                    self.push(p, f, owner);
                }
            }
        }
        for p in shape_prims(&g.shape, width, false) {
            self.push(p, stroke, owner);
        }
    }

    fn polyline(&mut self, pts: &[Point], color: Rgba, width: f32, owner: Option<Owner>) {
        if pts.len() >= 2 {
            self.push(
                Prim::Stroke {
                    points: pts.iter().map(|p| pt(*p)).collect(),
                    width,
                    closed: false,
                },
                color,
                owner,
            );
        }
    }

    fn pin(&mut self, p: &Pin, owner: Owner) {
        if p.hidden {
            return;
        }
        let th = self.theme;
        let color = col(p.color, th.pin);
        let end = p.body_end();
        let line = LINE * 0.85;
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
        self.polyline(&[p.position, line_end], color, line, Some(owner));
        if inverted {
            self.push(
                Prim::Circle {
                    center: pt(along(end, -bubble)),
                    radius: len(bubble),
                    width: line,
                },
                color,
                Some(owner),
            );
        }
        if matches!(
            p.decoration,
            PinDecoration::Clock | PinDecoration::InvertedClock | PinDecoration::FallingEdgeClock
        ) {
            let k = mm(0.635);
            self.polyline(
                &[side(end, k), along(end, k), side(end, -k)],
                color,
                line,
                Some(owner),
            );
        }
        let dir = normalize_degrees(p.direction);
        let vertical = (dir - 90.0).abs() < 1.0 || (dir - 270.0).abs() < 1.0;
        let rotation = if vertical { 90.0 } else { 0.0 };
        let toward_body_is_forward = if vertical {
            (dir - 90.0).abs() < 1.0
        } else {
            !(90.0..=270.0).contains(&dir)
        };
        let gap = mm(0.25);
        let show_name = p.show_name && !p.name.is_empty() && p.name != "~";
        let side_offset = |q: Point, d: Coord| {
            if vertical {
                Point::new(q.x - d, q.y)
            } else {
                Point::new(q.x, q.y + d)
            }
        };
        let mk = |s: &str, position: Point, height: Coord, h: HAlign, v: VAlign| Text {
            text: s.to_owned(),
            position,
            rotation,
            style: ecad_model::geometry::TextStyle {
                height,
                h_align: h,
                v_align: v,
                ..Default::default()
            },
            visible: true,
        };
        if show_name {
            let t = if p.name_offset > 0 {
                let h = if toward_body_is_forward {
                    HAlign::Left
                } else {
                    HAlign::Right
                };
                mk(
                    &p.name,
                    along(end, p.name_offset),
                    p.name_size,
                    h,
                    VAlign::Middle,
                )
            } else {
                mk(
                    &p.name,
                    side_offset(along(p.position, p.length / 2), gap),
                    p.name_size,
                    HAlign::Center,
                    VAlign::Bottom,
                )
            };
            self.text(&t, th.pin_name, Some(owner));
        }
        if p.show_number && !p.number.is_empty() {
            let mid = along(p.position, p.length / 2);
            let (pos, v) = if p.name_offset > 0 || !show_name {
                (side_offset(mid, gap), VAlign::Bottom)
            } else {
                (side_offset(mid, -gap), VAlign::Top)
            };
            self.text(
                &mk(&p.number, pos, p.number_size, HAlign::Center, v),
                th.pin_number,
                Some(owner),
            );
        }
    }

    fn label(&mut self, l: &NetLabel, owner: Owner) {
        let th = self.theme;
        for g in &l.graphics {
            self.graphic(g, th.body, Some(owner));
        }
        if !l.text.visible {
            return;
        }
        let color = col(
            l.text.style.color,
            match l.kind {
                LabelKind::Local | LabelKind::Power => th.label,
                LabelKind::SheetPin => th.sheet,
                _ => th.global_label,
            },
        );
        match label_outline(l) {
            None => self.text(&l.text, color, Some(owner)),
            Some((outline, text)) => {
                self.push(
                    Prim::Stroke {
                        points: outline.iter().map(|p| pt(*p)).collect(),
                        width: LINE * 0.85,
                        closed: true,
                    },
                    color,
                    Some(owner),
                );
                self.text(&text, color, Some(owner));
            }
        }
    }
}

/// The outline of a port-style label (global, hierarchical, sheet pin or port) and its text
/// placed inside it, or `None` for labels drawn as plain text.
pub fn label_outline(l: &NetLabel) -> Option<(Vec<Point>, Text)> {
    let has_outline = !matches!(l.shape, LabelShape::None)
        && l.kind != LabelKind::Local
        && l.kind != LabelKind::Power;
    if !has_outline {
        return None;
    }
    let h = l.text.style.height;
    let chars = l.text.text.chars().count() as f64;
    let len = l
        .length
        .unwrap_or_else(|| (chars * h as f64 * 0.95).round() as Coord + h);
    let half = (h as f64 * 0.75).round() as Coord;
    let nose = half;
    let base = l.text.position;
    let dir = normalize_degrees(l.text.rotation);
    let local = |x: Coord, y: Coord| Point::new(base.x + x, base.y + y).rotated(base, dir);
    let (start_nose, end_nose) = match l.shape {
        LabelShape::Input => (true, false),
        LabelShape::Output => (false, true),
        LabelShape::Bidirectional | LabelShape::TriState => (true, true),
        _ => (false, false),
    };
    let x1 = if l.length.is_some() {
        len - if end_nose { nose } else { 0 }
    } else {
        len + if start_nose { nose } else { 0 }
    };
    let mut pts = Vec::new();
    if start_nose {
        pts.push(local(0, 0));
        pts.push(local(nose, half));
    } else {
        pts.push(local(0, half));
    }
    if end_nose {
        pts.extend([local(x1, half), local(x1 + nose, 0), local(x1, -half)]);
    } else {
        pts.extend([local(x1, half), local(x1, -half)]);
    }
    pts.push(if start_nose {
        local(nose, -half)
    } else {
        local(0, -half)
    });
    let text_start = if start_nose { nose + h / 3 } else { h / 2 };
    let mut t = l.text.clone();
    t.position = local(text_start, 0);
    t.rotation = dir;
    t.style.h_align = HAlign::Left;
    t.style.v_align = VAlign::Middle;
    Some((pts, t))
}

/// One sheet as a single-layer drawing. Symbol parts are owned by [`Owner::Symbol`] and
/// [`Owner::Pin`], labels by [`Owner::Label`], wires by [`Owner::Wire`].
pub fn sheet_drawing(sheet: &Sheet, theme: &SheetTheme) -> Drawing {
    let mut b = B {
        theme,
        items: Vec::new(),
    };
    let mut page = Bounds::EMPTY;
    let pb = sheet.page_bbox();
    if !pb.is_empty() {
        page.include(pt(pb.min));
        page.include(pt(pb.max));
    }
    if page.is_empty() {
        page = Bounds {
            min: [0.0, 0.0],
            max: [297.0, 210.0],
        };
    }
    if sheet.paper.is_some() {
        frame(&mut b, page, sheet);
    }
    let mut images = Vec::new();
    for img in &sheet.images {
        images.push(Image {
            mime: img.mime.clone(),
            data: img.data.clone(),
        });
        b.push(
            Prim::Image {
                min: pt(img.min),
                max: pt(img.max),
                image: images.len() - 1,
            },
            theme.note,
            None,
        );
    }
    for g in &sheet.graphics {
        b.graphic(g, theme.note, None);
    }
    for t in &sheet.texts {
        b.text(t, col(t.style.color, theme.note), None);
    }
    for (si, s) in sheet.sheet_symbols.iter().enumerate() {
        let min = Point::new(s.position.x, s.position.y - s.size.height);
        let max = Point::new(s.position.x + s.size.width, s.position.y);
        let shape = Shape::Rect {
            min,
            max,
            corner_radius: 0,
        };
        if let Fill::Color(c) = s.fill
            && c.a > 0
        {
            for p in shape_prims(&shape, 0.0, true) {
                b.push(p, Rgba::from(c), Some(Owner::SheetSymbol(si)));
            }
        }
        for p in shape_prims(&shape, width_or(s.stroke, LINE), false) {
            b.push(
                p,
                col(s.stroke.color, theme.sheet),
                Some(Owner::SheetSymbol(si)),
            );
        }
        let name = Text {
            text: s.name.clone(),
            position: Point::new(s.position.x, s.position.y + mm(0.6)),
            rotation: 0.0,
            style: ecad_model::geometry::TextStyle {
                height: mm(1.27),
                h_align: HAlign::Left,
                v_align: VAlign::Bottom,
                ..Default::default()
            },
            visible: true,
        };
        b.text(&name, theme.sheet, Some(Owner::SheetSymbol(si)));
        for (pi, p) in s.pins.iter().enumerate() {
            b.label(p, Owner::SheetPin { sheet: si, pin: pi });
        }
    }
    for (si, sym) in sheet.symbols.iter().enumerate() {
        for g in &sym.graphics {
            b.graphic(g, theme.body, Some(Owner::Symbol(si)));
        }
        for (pi, p) in sym.pins.iter().enumerate() {
            b.pin(
                p,
                Owner::Pin {
                    symbol: si,
                    pin: pi,
                },
            );
        }
        for f in &sym.fields {
            let c = match f.name.as_str() {
                "Reference" => theme.reference,
                "" => theme.body,
                _ => theme.value,
            };
            b.text(&f.text, col(f.text.style.color, c), Some(Owner::Symbol(si)));
        }
    }
    for (wi, w) in sheet.wires.iter().enumerate() {
        b.polyline(
            &w.points,
            col(w.stroke.color, theme.wire),
            width_or(w.stroke, LINE),
            Some(Owner::Wire(wi)),
        );
    }
    for w in &sheet.bus_entries {
        b.polyline(
            &w.points,
            col(w.stroke.color, theme.wire),
            width_or(w.stroke, LINE),
            None,
        );
    }
    for w in &sheet.buses {
        b.polyline(
            &w.points,
            col(w.stroke.color, theme.bus),
            width_or(w.stroke, LINE) * 2.5,
            None,
        );
    }
    for j in &sheet.junctions {
        let d = if j.diameter > 0 {
            len(j.diameter)
        } else {
            0.915
        };
        b.push(
            Prim::Circle {
                center: pt(j.position),
                radius: d / 2.0,
                width: 0.0,
            },
            col(j.color, theme.junction),
            None,
        );
    }
    for p in &sheet.no_connects {
        let s = mm(0.635);
        b.polyline(
            &[Point::new(p.x - s, p.y - s), Point::new(p.x + s, p.y + s)],
            theme.no_connect,
            LINE,
            None,
        );
        b.polyline(
            &[Point::new(p.x - s, p.y + s), Point::new(p.x + s, p.y - s)],
            theme.no_connect,
            LINE,
            None,
        );
    }
    for (li, l) in sheet.labels.iter().enumerate() {
        b.label(l, Owner::Label(li));
    }
    let mut layer = DrawLayer::new(
        "sheet",
        sheet.name.clone(),
        LayerKind::Schematic,
        theme.body,
        true,
    );
    layer.items = b.items;
    let frame = if sheet.paper.is_some() {
        page
    } else {
        let mut c = layer.bounds();
        if c.is_empty() {
            c = page;
        }
        c.expand(5.0)
    };
    let _ = DEFAULT_WIRE_WIDTH;
    Drawing {
        layers: vec![layer],
        frame,
        background: theme.background,
        substrate: None,
        mirrored: false,
        images,
    }
}

fn frame(b: &mut B<'_>, page: Bounds, sheet: &Sheet) {
    let th = b.theme;
    let m = 10.0;
    let (min, max) = (
        [page.min[0] + m, page.min[1] + m],
        [page.max[0] - m, page.max[1] - m],
    );
    let rect = |a: [f32; 2], c: [f32; 2]| vec![a, [c[0], a[1]], c, [a[0], c[1]]];
    b.push(
        Prim::Stroke {
            points: rect(min, max),
            width: 0.15,
            closed: true,
        },
        th.frame,
        None,
    );
    let (w, h) = (110.0, 32.0);
    let tb_min = [max[0] - w, min[1]];
    b.push(
        Prim::Stroke {
            points: rect(tb_min, [max[0], min[1] + h]),
            width: 0.15,
            closed: true,
        },
        th.frame,
        None,
    );
    let rows = [
        ("Title", sheet.title_block.get("title")),
        ("Rev", sheet.title_block.get("rev")),
        ("Date", sheet.title_block.get("date")),
        ("Company", sheet.title_block.get("company")),
    ];
    for (i, (k, v)) in rows.iter().enumerate() {
        b.push(
            Prim::Text {
                text: format!("{k}: {}", v.map_or("", String::as_str)),
                position: [tb_min[0] + 2.0, tb_min[1] + h - 6.0 - 7.0 * i as f32],
                height: if i == 0 { 2.0 } else { 1.5 },
                rotation: 0.0,
                anchor: Anchor {
                    h: HAlign::Left,
                    v: VAlign::Bottom,
                },
                mirrored: false,
                bold: i == 0,
            },
            th.frame,
            None,
        );
    }
}
