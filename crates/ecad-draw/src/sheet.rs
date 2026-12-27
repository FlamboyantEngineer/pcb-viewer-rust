//! Schematic sheets as display lists.

use std::borrow::Cow;

use ecad_model::geometry::{
    Color, Coord, Dash, Fill, HAlign, Point, Shape, Stroke, Text, TextMetrics, VAlign, mm,
    normalize_degrees,
};
use ecad_model::schematic::{
    FieldRole, LabelKind, LabelShape, NetLabel, PageFrame, Pin, PinDecoration, PinElectrical,
    SchArea, SchAreaKind, SchGraphic, SchHyperlink, SchImage, SchSymbol, SchTextBox, Sheet,
    SheetSymbol, Wire, unit_letters,
};

mod pin_pads;

use crate::board::readable;
use crate::font::{AUTOMATIC_THICKNESS, StrokeStyle};
use crate::{
    Anchor, Bounds, DrawLayer, Drawing, Grid, HAIRLINE, Image, Item, LayerKind, Owner, Prim, Rgba,
    TextFont, contour_pts, flatten_shape, len, line_width, pt, shape_prims, text_prim, wrap_words,
};

/// Which tool's look a sheet is drawn in: page frame, title block and default colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SheetStyle {
    /// KiCad's drawing sheet and default colour theme.
    #[default]
    KiCad,
    /// Altium's sheet border, reference zones and standard title block.
    Altium,
}

/// Colours of a schematic.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetTheme {
    /// Frame and title block layout.
    pub style: SheetStyle,
    /// Paper.
    pub background: Rgba,
    /// Use the paper colour the sheet itself sets, when it sets one.
    pub sheet_background: bool,
    /// Colour around the paper (Altium's grey workspace), or `None` to fill the whole view
    /// with the paper colour.
    pub workspace: Option<Rgba>,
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
    /// Values.
    pub value: Rgba,
    /// Other symbol fields.
    pub field: Rgba,
    /// Local labels.
    pub label: Rgba,
    /// Global labels.
    pub global_label: Rgba,
    /// Hierarchical labels.
    pub hier_label: Rgba,
    /// Free text and drawings.
    pub note: Rgba,
    /// Hierarchical sheet symbols.
    pub sheet: Rgba,
    /// Sheet symbol names.
    pub sheet_name: Rgba,
    /// Sheet symbol file names.
    pub sheet_file: Rgba,
    /// Sheet symbol pins.
    pub sheet_pin: Rgba,
    /// No-connect markers.
    pub no_connect: Rgba,
    /// Default line width, millimetres.
    pub line: f32,
    /// Draw the border and the title block on a sheet with paper, as far as its own
    /// [`Sheet::frame`] asks for them. Without them the paper is still the area to frame.
    pub page_frame: bool,
    /// Grey and cross out the parts that are not populated.
    pub mark_unfitted: bool,
}

impl SheetTheme {
    /// KiCad's default ("KiCad Default") schematic colours, so that a sheet
    /// looks as it does there (recorded in `THIRD-PARTY.md`).
    pub fn kicad() -> Self {
        Self {
            style: SheetStyle::KiCad,
            background: Rgba::hex(0xf5_f4ef),
            sheet_background: true,
            workspace: None,
            frame: Rgba::hex(0x84_0000),
            wire: Rgba::hex(0x00_9600),
            bus: Rgba::hex(0x00_0084),
            junction: Rgba::hex(0x00_9600),
            body: Rgba::hex(0x84_0000),
            body_fill: Rgba::hex(0xff_ffc2),
            pin: Rgba::hex(0x84_0000),
            pin_name: Rgba::hex(0x00_6464),
            pin_number: Rgba::hex(0xa9_0000),
            reference: Rgba::hex(0x00_6464),
            value: Rgba::hex(0x00_6464),
            field: Rgba::hex(0x84_0084),
            label: Rgba::hex(0x0f_0f0f),
            global_label: Rgba::hex(0x84_0000),
            hier_label: Rgba::hex(0x72_5600),
            note: Rgba::hex(0x00_00c2),
            sheet: Rgba::hex(0x84_0000),
            sheet_name: Rgba::hex(0x00_6464),
            sheet_file: Rgba::hex(0x72_5600),
            sheet_pin: Rgba::hex(0x00_6464),
            no_connect: Rgba::hex(0x00_0084),
            line: 0.1524,
            page_frame: true,
            mark_unfitted: true,
        }
    }

    /// Altium Designer's default schematic colours, used where the file sets none.
    pub fn altium() -> Self {
        Self {
            style: SheetStyle::Altium,
            background: Rgba::hex(0xff_fcf8),
            sheet_background: true,
            workspace: Some(Rgba::hex(0xde_dede)),
            frame: Rgba::hex(0x00_0000),
            wire: Rgba::hex(0x00_0080),
            bus: Rgba::hex(0x00_0080),
            junction: Rgba::hex(0x00_0080),
            body: Rgba::hex(0x80_0000),
            body_fill: Rgba::hex(0xff_ffb0),
            pin: Rgba::hex(0x00_0000),
            pin_name: Rgba::hex(0x00_0000),
            pin_number: Rgba::hex(0x00_0000),
            reference: Rgba::hex(0x00_0080),
            value: Rgba::hex(0x00_0080),
            field: Rgba::hex(0x00_0080),
            label: Rgba::hex(0x80_0000),
            global_label: Rgba::hex(0x80_0000),
            hier_label: Rgba::hex(0x80_0000),
            note: Rgba::hex(0x00_0000),
            sheet: Rgba::hex(0x80_0000),
            sheet_name: Rgba::hex(0x00_0000),
            sheet_file: Rgba::hex(0x00_0000),
            sheet_pin: Rgba::hex(0x00_0000),
            no_connect: Rgba::hex(0xff_0000),
            line: 0.254,
            page_frame: true,
            mark_unfitted: false,
        }
    }

    /// The default look of the tool a design came from.
    pub fn for_format(format: ecad_model::SourceFormat) -> Self {
        match format {
            ecad_model::SourceFormat::Altium => Self::altium(),
            _ => Self::kicad(),
        }
    }
}

impl Default for SheetTheme {
    fn default() -> Self {
        Self::kicad()
    }
}

/// Altium's grey for a logical name or number beside the physical one.
const ALTIUM_SECONDARY: Rgba = Rgba::hex(0xb0_adab);

struct B<'a> {
    theme: &'a SheetTheme,
    items: Vec<Item>,
    /// Frame colour the sheet sets, over the theme's.
    theme_frame: Option<Rgba>,
    /// Label text gap as a fraction of the text height.
    label_offset_ratio: f64,
}

fn col(c: Option<Color>, d: Rgba) -> Rgba {
    c.map_or(d, Rgba::from)
}

/// The pin, level when its direction is not finite.
fn with_finite_direction(p: &Pin) -> Cow<'_, Pin> {
    let mut p = Cow::Borrowed(p);
    if !p.direction.is_finite() {
        p.to_mut().direction = 0.0;
    }
    p
}

/// The stroke's width, or the theme's for a zero ("default") width. Callers skip strokes
/// that are not stroked at all ([`Stroke::is_none`]).
fn width_or(s: Stroke, d: f32) -> f32 {
    if s.width > 0 { len(s.width) } else { d }
}

impl B<'_> {
    fn push(&mut self, prim: Prim, color: Rgba, owner: Option<Owner>) {
        self.items
            .push(Item::new(prim).color(Some(color)).owner(owner));
    }

    /// A text from the source: its own metrics decide its typeface.
    fn text(&mut self, t: &Text, color: Rgba, owner: Option<Owner>) {
        self.text_with(t, color, owner, false, false);
    }

    /// A net identifier from the source (label, port, sheet entry): Altium's backslash
    /// overbars apply.
    fn net_text(&mut self, t: &Text, color: Rgba, owner: Option<Owner>) {
        self.text_with(t, color, owner, true, false);
    }

    /// A text the drawer builds itself (pin names and numbers, default sheet symbol names):
    /// it has no source metrics, so the theme's style picks its typeface.
    fn drawn_text(&mut self, t: &Text, color: Rgba, owner: Option<Owner>, bars: bool) {
        self.text_with(t, color, owner, bars, true);
    }

    fn text_with(&mut self, t: &Text, color: Rgba, owner: Option<Owner>, bars: bool, drawn: bool) {
        if let Some(prim) = self.sheet_text(t, bars, drawn) {
            self.push(prim, color, owner);
        }
    }

    /// The primitive a sheet text draws as, `None` when hidden or empty.
    fn sheet_text(&self, t: &Text, bars: bool, drawn: bool) -> Option<Prim> {
        if !t.visible || t.text.is_empty() {
            return None;
        }
        let (rotation, anchor) = readable(
            t.rotation,
            Anchor {
                h: t.style.h_align,
                v: t.style.v_align,
            },
        );
        let mut prim = text_prim(t, rotation, anchor, false);
        let altium = if drawn {
            self.theme.style == SheetStyle::Altium
        } else {
            t.style.metrics == TextMetrics::Altium
        };
        if let Prim::Text { net_bars, .. } = &mut prim {
            // In KiCad a backslash is a character of the net's name.
            *net_bars = bars && altium;
        }
        if let Prim::Text { font, kicad_em, .. } = &mut prim
            && altium
            && matches!(font, TextFont::Stroke)
        {
            // Altium sheets use TrueType text; Times New Roman is the default system font,
            // sized by its cap height.
            *font = TextFont::Serif;
            *kicad_em = false;
        }
        if let Prim::Text {
            font,
            metrics: TextMetrics::Altium,
            anchor: Anchor {
                v: VAlign::Bottom, ..
            },
            height,
            rotation,
            position,
            ..
        } = &mut prim
            && !drawn
            && *font != TextFont::Stroke
        {
            // Altium puts the bottom of a TrueType character cell, descent included, on a
            // bottom anchor: the baseline sits one descent above it, along the text's up.
            let lift = *height / font.cap_ratio() * crate::OUTLINE_DESCENT;
            let (sin, cos) = rotation.to_radians().sin_cos();
            position[0] -= sin * lift;
            position[1] += cos * lift;
        }
        if let Prim::Text {
            font: TextFont::Stroke,
            metrics: TextMetrics::KiCad,
            thickness,
            ..
        } = &mut prim
        {
            *thickness = kicad_text_pen(t, self.theme.line);
        }
        Some(prim)
    }

    fn graphic(&mut self, g: &SchGraphic, default: Rgba, owner: Option<Owner>) {
        let stroke = col(g.stroke.color, default);
        let width = width_or(g.stroke, self.theme.line);
        let fill = match g.fill {
            Fill::Color(c) if c.a > 0 => Some(Rgba::from(c)),
            Fill::None | Fill::Color(_) => None,
            Fill::Outline => Some(stroke),
            Fill::Background => Some(self.theme.body_fill),
        };
        if let Some(f) = fill {
            for p in fill_prims(g) {
                self.push(p, f, owner);
            }
        }
        if g.stroke.is_none() {
            return;
        }
        for p in crate::body_prims(&g.shape, &g.stroke, width, false) {
            self.push_dashed(p, g.stroke.dash, stroke, owner);
        }
        // Line endings are never dashed (KiCad draws them solid).
        for p in crate::ending_prims(&g.shape, &g.stroke, width) {
            self.push(p, stroke, owner);
        }
    }

    /// Pushes a stroke, split into dashes when the style asks for them.
    fn push_dashed(&mut self, p: Prim, dash: Dash, color: Rgba, owner: Option<Owner>) {
        for d in crate::dash_prim(p, dash) {
            self.push(d, color, owner);
        }
    }

    /// A text box: its rectangle with the box's stroke and fill, then its text from the
    /// anchor the reader placed, its words wrapped to [`SchTextBox::wrap_width`] as KiCad
    /// wraps them ([`crate::wrap_words`], measured in the typeface the text is drawn in).
    fn text_box(&mut self, tb: &SchTextBox, default: Rgba, owner: Option<Owner>) {
        let g = SchGraphic {
            shape: Shape::Rect {
                min: tb.min,
                max: tb.max,
                corner_radius: 0,
            },
            stroke: tb.stroke,
            fill: tb.fill,
        };
        self.graphic(&g, default, owner);
        let Some(mut prim) = self.sheet_text(&tb.text, false, false) else {
            return;
        };
        let pen = prim.pen();
        // The bundled outline face can put a line just over the nominal
        // width of an Altium note. Allow rounding to the nearest 10 mil
        // sheet unit, limited to available padding on unframed notes.
        let allowance = if tb.text.style.metrics == TextMetrics::Altium
            && tb.text.rotation == 0.0
            && tb.stroke.is_none()
            && tb.fill == Fill::None
        {
            tb.margins.left.min(tb.margins.right).clamp(0, mm(0.127))
        } else {
            0
        };
        let wrapped = wrap_words(
            &tb.text.text,
            len(tb.wrap_width()) + len(allowance),
            pen,
            |s| line_width(&prim, s).unwrap_or(0.0),
        );
        if let Prim::Text { text, .. } = &mut prim {
            *text = wrapped;
        }
        self.push(prim, col(tb.text.style.color, default), owner);
    }

    /// A compile mask, blanket or rule area (AS11, R12). Compile masks and blankets shade
    /// the region they cover with a translucent tint of their fill (Altium draws both
    /// see-through), a blanket's and a rule area's outline is dashed even when the source
    /// stores a solid line, and a collapsed compile mask shows only its corner triangle.
    fn area(&mut self, a: &SchArea) {
        let th = self.theme;
        let mut g = a.graphic.clone();
        let tint = |c: Option<Rgba>| {
            let c = c.unwrap_or(th.note);
            c.with_alpha(c.0[3].min(AREA_TINT))
        };
        let fill = match g.fill {
            Fill::Color(c) if c.a > 0 => Some(Rgba::from(c)),
            Fill::Outline => Some(col(g.stroke.color, th.note)),
            _ => None,
        };
        match a.kind {
            SchAreaKind::CompileMask if a.collapsed => {
                // Only the corner triangle at the top left shows.
                let mut bb = Bounds::EMPTY;
                for p in contour_pts(&a.region.outline) {
                    bb.include(p);
                }
                if bb.is_empty() {
                    return;
                }
                let k = COLLAPSED_MASK.min(bb.size()[0]).min(bb.size()[1]);
                let (x, y) = (bb.min[0], bb.max[1]);
                self.push(
                    Prim::Fill {
                        rings: vec![vec![[x, y], [x + k, y], [x, y - k]]],
                    },
                    fill.unwrap_or(th.note),
                    None,
                );
                return;
            }
            SchAreaKind::CompileMask | SchAreaKind::Blanket => {
                for prim in crate::tess::fill_prims(crate::polygon_rings(&a.region)) {
                    self.push(prim, tint(fill), None);
                }
            }
            SchAreaKind::RuleArea => {}
        }
        g.fill = if a.kind == SchAreaKind::RuleArea {
            g.fill
        } else {
            Fill::None
        };
        if a.kind != SchAreaKind::CompileMask && g.stroke.dash == Dash::Solid {
            g.stroke.dash = Dash::Dash;
        }
        self.graphic(&g, th.note, None);
    }

    /// A hyperlink: its text, underlined so it reads as a link (AS11, R12).
    fn hyperlink(&mut self, h: &SchHyperlink) {
        let color = col(h.text.style.color, self.theme.note);
        let Some(prim) = self.sheet_text(&h.text, false, false) else {
            return;
        };
        // Lay the line under the level text, then turn it with the text about the anchor.
        let mut level = prim.clone();
        let Prim::Text {
            text,
            position: [x, y],
            rotation,
            height,
            anchor,
            font,
            ..
        } = &mut level
        else {
            return;
        };
        let (sin, cos) = std::mem::take(rotation).to_radians().sin_cos();
        let (x, y, h_align, height) = (*x, *y, anchor.h, *height);
        // The box of outline text is an estimate; its measured width is not.
        let measured = (*font != TextFont::Stroke).then(|| {
            text.split('\n')
                .filter_map(|line| line_width(&prim, line))
                .fold(0.0, f32::max)
        });
        let b = Item::new(level).bounds();
        let ends = match (measured, h_align) {
            (None, _) => [b.min[0] - x, b.max[0] - x],
            (Some(w), HAlign::Left) => [0.0, w],
            (Some(w), HAlign::Center) => [-w / 2.0, w / 2.0],
            (Some(w), HAlign::Right) => [-w, 0.0],
        };
        let drop = b.min[1] - y;
        let points = ends.map(|along| [x + along * cos - drop * sin, y + along * sin + drop * cos]);
        self.push(prim, color, None);
        self.push(
            Prim::Stroke {
                points: points.to_vec(),
                width: (height / 10.0).max(HAIRLINE),
                closed: false,
            },
            color,
            None,
        );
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

    /// A signal harness, as Altium draws it: a translucent 50 mil band with a darker centre
    /// line and a 45 degree mark every 100 mil, the first 40 mil from each segment's start.
    /// Draw the band first so its rounded ends stop underneath each terminal.
    fn harness(&mut self, wire: &Wire) {
        const MIL: f32 = 0.0254;
        let line = len(wire.stroke.width).max(10.0 * MIL);
        let band = line + 40.0 * MIL;
        let ink = Rgba::hex(0xae_bbe7).with_alpha(128);
        self.polyline(
            &wire.points,
            Rgba::hex(0xcd_dafe).with_alpha(128),
            band,
            None,
        );
        self.polyline(&wire.points, ink, line, None);
        let h = band / 2.0;
        // Half the mark's width along the trunk.
        let t = band * 0.2;
        for pair in wire.points.windows(2) {
            let [x, y] = pt(pair[0]);
            let [end_x, end_y] = pt(pair[1]);
            let length = (end_x - x).hypot(end_y - y);
            if length < 0.001 {
                continue;
            }
            let (dx, dy) = ((end_x - x) / length, (end_y - y) / length);
            let at = |along: f32, across: f32| {
                [x + dx * along - dy * across, y + dy * along + dx * across]
            };
            let mut c = (40.0 * MIL).min(length / 2.0);
            let mut marks = 0;
            while c <= length.max(80.0 * MIL) - 40.0 * MIL && marks < 4096 {
                self.push(
                    Prim::Fill {
                        rings: vec![vec![
                            at(c - h - t, h),
                            at(c - h + t, h),
                            at(c + h + t, -h),
                            at(c + h - t, -h),
                        ]],
                    },
                    ink,
                    None,
                );
                c += 100.0 * MIL;
                marks += 1;
            }
        }
    }

    /// Three folded arrows, centered in the device body. Drawing these as filled
    /// geometry avoids reliance on availability or style of a Unicode symbol.
    fn device_mark(&mut self, min: Point, max: Point, owner: Owner) {
        let [x0, y0] = pt(min);
        let [x1, y1] = pt(max);
        let scale = (y1 - y0).min(x1 - x0) * 0.6;
        if scale <= 0.0 {
            return;
        }
        let (cx, cy) = (f32::midpoint(x0, x1), f32::midpoint(y0, y1));
        let front = [
            [-0.1, -0.285],
            [0.085, -0.105],
            [0.085, -0.195],
            [0.435, -0.195],
            [0.5, -0.145],
            [0.39, -0.34],
            [0.34, -0.375],
            [0.085, -0.375],
            [0.085, -0.465],
        ];
        let fold = [
            [0.42, -0.18],
            [0.295, -0.18],
            [0.205, -0.026],
            [0.36, 0.065],
            [0.504, -0.144],
        ];
        for i in 0..3 {
            let angle = i as f32 * std::f32::consts::TAU / 3.0;
            let (sin, cos) = angle.sin_cos();
            for (face, color) in [
                (&front[..], Rgba::hex(0x31_aa8b).with_alpha(118)),
                (&fold[..], Rgba::hex(0x22_9879).with_alpha(121)),
            ] {
                let points = face
                    .iter()
                    .map(|&[u, v]| {
                        [
                            cx + scale * (u * cos - v * sin),
                            cy + scale * (u * sin + v * cos),
                        ]
                    })
                    .collect();
                self.push(
                    Prim::Fill {
                        rings: vec![points],
                    },
                    color,
                    Some(owner),
                );
            }
        }
    }

    fn pin(&mut self, p: &Pin, owner: Owner) {
        if p.hidden {
            return;
        }
        let p = &*with_finite_direction(p);
        let th = self.theme;
        let color = col(p.color, th.pin);
        let end = p.body_end();
        let line = th.line;
        // Decoration marks take the pin's own symbol line width when it has one (AS6).
        let mark = p.decoration_width.filter(|&w| w > 0).map_or(line, len);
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
        let kicad = th.style == SheetStyle::KiCad;
        // KiCad sizes the marks from the pin's text : outside the body half
        // the number size, inside it half the name size, else half the number size (D5-10).
        let half_or = |size: Coord| if size > 0 { size / 2 } else { mm(0.635) };
        let bubble = if kicad {
            half_or(p.number_size)
        } else {
            mm(0.635)
        };
        let no_connect = kicad && p.electrical == PinElectrical::NoConnect;
        // A no-connect pin is its plain line and an X on the connection point, whatever its
        // decoration. The X reaches 15 mil to every side (D5-3).
        let decoration = if no_connect {
            PinDecoration::Line
        } else {
            p.decoration
        };
        if no_connect {
            let r = mm(0.381);
            let q = p.position;
            for corner in [Point::new(r, r), Point::new(-r, r)] {
                self.polyline(&[q - corner, q + corner], color, line, Some(owner));
            }
        }
        let inverted = matches!(
            decoration,
            PinDecoration::Inverted | PinDecoration::InvertedClock
        );
        // A falling-edge clock's wedge sits outside the body on the pin, with its tip where
        // the pin line starts (KiCad `edge_clock_high`).
        let falling = decoration == PinDecoration::FallingEdgeClock;
        let k = if !kicad {
            mm(0.635)
        } else if p.name_size > 0 {
            p.name_size / 2
        } else {
            half_or(p.number_size)
        };
        // Altium shows the electrical direction on an otherwise undecorated pin.
        // Keep the stem outside the hollow arrows, including on short/rotated pins.
        let altium = th.style == SheetStyle::Altium;
        let arrows = altium
            && decoration == PinDecoration::Line
            && p.length > 0
            && matches!(
                p.electrical,
                PinElectrical::Input | PinElectrical::Output | PinElectrical::Bidirectional
            );
        let line_end = if arrows {
            let pair = p.electrical == PinElectrical::Bidirectional;
            let reach = mm(1.524).min(if pair { p.length / 2 } else { p.length });
            let wing = reach / 3;
            let outer = along(end, if pair { -2 * reach } else { -reach });
            let mut arrow = |tip, base| {
                let points = vec![pt(tip), pt(side(base, wing)), pt(side(base, -wing))];
                self.push(
                    Prim::Stroke {
                        points,
                        width: 0.0762,
                        closed: true,
                    },
                    color,
                    Some(owner),
                );
            };
            if pair {
                let gap = reach / 12;
                arrow(end, along(end, -reach + gap));
                arrow(outer, along(end, -reach - gap));
                self.polyline(
                    &[along(end, -reach + gap), along(end, -reach - gap)],
                    color,
                    line,
                    Some(owner),
                );
            } else if p.electrical == PinElectrical::Input {
                arrow(end, outer);
            } else {
                arrow(outer, end);
            }
            outer
        } else if inverted {
            along(end, -2 * bubble)
        } else if falling {
            along(end, -k)
        } else {
            end
        };
        if !arrows || line_end != p.position {
            self.polyline(&[p.position, line_end], color, line, Some(owner));
        }
        if inverted {
            self.push(
                Prim::Circle {
                    center: pt(along(end, -bubble)),
                    radius: len(bubble),
                    width: mark,
                },
                color,
                Some(owner),
            );
        }
        if falling {
            self.polyline(
                &[side(end, k), along(end, -k), side(end, -k)],
                color,
                mark,
                Some(owner),
            );
        }
        // A clock wedge inside the body; `ClockLow` adds the active-low triangle outside.
        if matches!(
            decoration,
            PinDecoration::Clock | PinDecoration::InvertedClock | PinDecoration::ClockLow
        ) {
            self.polyline(
                &[side(end, k), along(end, k), side(end, -k)],
                color,
                mark,
                Some(owner),
            );
        }
        // The marks KiCad draws outside the body end (its pin decorations, in decoration
        // sizes): `out` runs from the body toward the connection point, `up` is +Y for a
        // horizontal pin and -X for a vertical one.
        let horizontal = sin.abs() < 0.5;
        let out = |d: Coord| along(end, -d);
        let up = |q: Point, d: Coord| {
            if horizontal {
                q + Point::new(0, d)
            } else {
                q - Point::new(d, 0)
            }
        };
        let diam = bubble.saturating_mul(2);
        match decoration {
            PinDecoration::InputLow | PinDecoration::ClockLow => {
                self.polyline(
                    &[out(diam), up(out(diam), diam), end],
                    color,
                    mark,
                    Some(owner),
                );
            }
            PinDecoration::OutputLow => {
                self.polyline(&[up(end, diam), out(diam)], color, mark, Some(owner));
            }
            PinDecoration::NonLogic => {
                for corner in [Point::new(bubble, bubble), Point::new(bubble, -bubble)] {
                    self.polyline(&[end - corner, end + corner], color, mark, Some(owner));
                }
            }
            _ => {}
        }
        let dir = normalize_degrees(p.direction);
        let vertical = (dir - 90.0).abs() < 1.0 || (dir - 270.0).abs() < 1.0;
        let rotation = if vertical { 90.0 } else { 0.0 };
        let toward_body_is_forward = if vertical {
            (dir - 90.0).abs() < 1.0
        } else {
            !(90.0..=270.0).contains(&dir)
        };
        // KiCad 11 plots the anchors 14 mil off the stem with its default 6 mil line.
        let gap = if kicad {
            mm(0.3556)
        } else {
            mm(0.1016) + mm(f64::from(line) / 2.0)
        };
        let show_name = p.show_name && !p.name.is_empty();
        let side_offset = |q: Point, d: Coord| {
            if vertical {
                q - Point::new(d, 0)
            } else {
                q + Point::new(0, d)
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
        // Altium measures its name margin from the body end along the pin for any sign
        // (zero or negative moves the name toward the pin) and keeps the number above the
        // pin, whatever mark the pin carries; KiCad's "name outside" layout (name above, number
        // below) is for KiCad pins.
        if show_name {
            let t = if p.name_offset > 0 || altium {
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
            self.drawn_text(&t, th.pin_name, Some(owner), true);
            self.name_stack_icon(p, &t, owner);
        }
        if p.show_number && !(p.number.is_empty() && p.pad_numbers.is_empty()) {
            let mid = along(p.position, p.length / 2);
            let (pos, h, v) = if altium {
                // Altium aligns the body-facing edge of the number even when the pin
                // has no direction symbol. The font descent gives the stem clearance.
                let half_digit = (p.number_size.saturating_mul(2) / 5).min(p.length / 2);
                let h = if toward_body_is_forward {
                    HAlign::Right
                } else {
                    HAlign::Left
                };
                (along(mid, half_digit), h, VAlign::Bottom)
            } else if p.name_offset > 0 || !show_name {
                (side_offset(mid, gap), HAlign::Center, VAlign::Bottom)
            } else {
                (side_offset(mid, -gap), HAlign::Center, VAlign::Top)
            };
            let text = mk(&p.number, pos, p.number_size, h, v);
            if altium {
                self.altium_pin_number(p, text, owner);
            } else if let Some(stack) = p.stack.as_deref().filter(|_| kicad) {
                self.stack_number(p, stack, &text, gap, owner);
            } else {
                self.drawn_text(&text, th.pin_number, Some(owner), false);
            }
        }
    }

    fn label(&mut self, l: &NetLabel, owner: Owner) {
        let th = self.theme;
        for g in &l.graphics {
            self.graphic(g, th.body, Some(owner));
        }
        self.label_parameters(l, owner);
        if !l.text.visible {
            return;
        }
        let color = col(
            l.text.style.color,
            match l.kind {
                LabelKind::Local | LabelKind::Power => th.label,
                LabelKind::SheetPin => th.sheet_pin,
                LabelKind::Hierarchical => th.hier_label,
                LabelKind::Global => th.global_label,
                LabelKind::Directive => th.note,
            },
        );
        if let Some(text) = l.artwork_text() {
            self.net_text(&text, color, Some(owner));
            return;
        }
        // The label's own metrics say whose rules place it, whatever the theme's colours.
        if l.text.style.metrics == TextMetrics::KiCad && l.kind == LabelKind::Directive {
            // A KiCad directive label (net-class flag) is its stem and end shape, which the
            // reader puts in `graphics`, and its fields, which are sheet texts (D5-1).
            self.net_text(&l.text, color, Some(owner));
            return;
        }
        if l.text.style.metrics == TextMetrics::KiCad
            && let Some((shape, text)) = kicad_label_with(l, self.label_offset_ratio, th.line)
        {
            if shape.len() > 1 {
                self.push(
                    Prim::Stroke {
                        points: shape.iter().map(|p| pt(*p)).collect(),
                        width: th.line,
                        closed: true,
                    },
                    color,
                    Some(owner),
                );
            }
            self.net_text(&text, color, Some(owner));
            return;
        }
        match label_outline(l) {
            None => self.net_text(&l.text, color, Some(owner)),
            Some((outline, text)) => {
                self.push(
                    Prim::Stroke {
                        points: outline.iter().map(|p| pt(*p)).collect(),
                        width: th.line,
                        closed: true,
                    },
                    color,
                    Some(owner),
                );
                self.net_text(&text, color, Some(owner));
            }
        }
    }
}

impl B<'_> {
    /// List fields below a directive without authored parameter text (AS11, R12).
    /// Altium stores shown children as separately positioned sheet texts. Listing its
    /// metadata here duplicates those texts and exposes hidden fields like `ClassName`.
    /// A KiCad directive label's fields are sheet texts placed by the file, so they are
    /// never listed again.
    fn label_parameters(&mut self, l: &NetLabel, owner: Owner) {
        if l.kind != LabelKind::Directive
            || l.text.style.metrics == TextMetrics::KiCad
            || (l.text.style.metrics == TextMetrics::Altium
                && (!l.graphics.is_empty() || !l.text.visible))
        {
            return;
        }
        let shown: Vec<String> = l
            .parameters
            .iter()
            .filter(|(k, _)| k.as_str() != "NoErc")
            .map(|(k, v)| format!("{k}: {v}"))
            .collect();
        if shown.is_empty() {
            return;
        }
        let height = if l.text.style.height > 0 {
            l.text.style.height
        } else {
            mm(1.27)
        };
        let t = Text {
            text: shown.join("\n"),
            position: l.text.position - Point::new(0, height.saturating_mul(3) / 2),
            rotation: 0.0,
            style: ecad_model::geometry::TextStyle {
                height,
                h_align: HAlign::Left,
                v_align: VAlign::Top,
                color: l.text.style.color,
                ..l.text.style.clone()
            },
            visible: true,
        };
        self.text(&t, col(l.text.style.color, self.theme.note), Some(owner));
    }
}

/// Most opacity of the tint that shades a compile mask or blanket.
const AREA_TINT: u8 = 0x40;

/// Side of the corner triangle of a collapsed compile mask, millimetres.
const COLLAPSED_MASK: f32 = 2.54;

/// The filled area of a schematic graphic. Closed shapes fill as drawn. An open polyline or
/// Bézier fills as closed by its chord (KiCad fills them whether or not the last point repeats
/// the first); an arc fills as the pie from its centre, as KiCad draws it, and only with a
/// solid fill (KiCad cannot tell which side of an arc is "inside" for a background fill).
fn fill_prims(g: &SchGraphic) -> Vec<Prim> {
    match &g.shape {
        Shape::Line { .. } => Vec::new(),
        Shape::Polyline { .. } | Shape::Bezier { .. } => {
            let mut flat = flatten_shape(&g.shape);
            let ring = flat.rings.swap_remove(0);
            if ring.len() >= 3 {
                crate::tess::fill_prims(vec![ring])
            } else {
                Vec::new()
            }
        }
        Shape::Arc { center, .. } => {
            if !matches!(g.fill, Fill::Outline | Fill::Color(_)) {
                return Vec::new();
            }
            let mut flat = flatten_shape(&g.shape);
            let mut ring = vec![pt(*center)];
            ring.append(&mut flat.rings[0]);
            crate::tess::fill_prims(vec![ring])
        }
        _ => shape_prims(&g.shape, 0.0, true)
            .into_iter()
            .filter(|p| matches!(p, Prim::Fill { .. } | Prim::Circle { .. }))
            .collect(),
    }
}

/// KiCad's default gap between label text and its wire, as a fraction of the text height.
const KICAD_TEXT_OFFSET_RATIO: f64 = 0.15;
/// The largest such gap drawn: a damaged project file can ask for any number, and more would
/// tear the label from its wire.
const MAX_TEXT_OFFSET_RATIO: f64 = 10.0;
/// KiCad's default schematic pen, which it also draws label text with.
const KICAD_PEN_MM: f64 = 0.1524;

/// The pen KiCad writes a schematic text with, millimetres: the text's own, else a fifth of the
/// height for bold text, else the default pen `line`, at most a quarter of the height.
fn kicad_text_pen(t: &Text, line: f32) -> f32 {
    let height = len(t.style.height);
    if t.style.thickness > AUTOMATIC_THICKNESS {
        len(t.style.thickness)
    } else if t.style.bold {
        height / 5.0
    } else {
        line.min(height * 0.25)
    }
}

/// The direction a KiCad label runs in. The file's angle, to the nearest quarter turn, is the
/// way the label leaves its anchor; its text is drawn upright all the same.
struct LabelAxis {
    anchor: Point,
    /// Unit vector along the label.
    run: (f64, f64),
    /// Unit vector towards the top of the text.
    up: (f64, f64),
}

impl LabelAxis {
    fn of(l: &NetLabel) -> Self {
        let quarter = (normalize_degrees(l.text.rotation) / 90.0).round() as i64;
        let (run, up) = match quarter.rem_euclid(4) {
            0 => ((1.0, 0.0), (0.0, 1.0)),
            1 => ((0.0, 1.0), (-1.0, 0.0)),
            2 => ((-1.0, 0.0), (0.0, 1.0)),
            _ => ((0.0, -1.0), (-1.0, 0.0)),
        };
        Self {
            anchor: l.text.position,
            run,
            up,
        }
    }

    /// The sheet point `along` the label and `across` it, towards the top of its text.
    fn point(&self, along: f64, across: f64) -> Point {
        let step = |run: f64, up: f64| (run * along + up * across).round() as Coord;
        Point::new(
            self.anchor.x.saturating_add(step(self.run.0, self.up.0)),
            self.anchor.y.saturating_add(step(self.run.1, self.up.1)),
        )
    }

    /// The label's text beginning at `position`, upright, running away from the anchor.
    fn text(&self, l: &NetLabel, position: Point, v_align: VAlign) -> Text {
        let mut text = l.text.clone();
        text.position = position;
        text.rotation = if self.up.1 > 0.0 { 0.0 } else { 90.0 };
        text.style.v_align = v_align;
        text.style.h_align = if self.run.0 + self.run.1 > 0.0 {
            HAlign::Left
        } else {
            HAlign::Right
        };
        text
    }
}

/// How KiCad draws local labels, hierarchical labels and sheet pins. A local label sits just
/// above its wire; a hierarchical label or sheet pin has a small flag one text height long at
/// the anchor and its text after it. Sheet pins use the opposite flag to the label (an input
/// pin points out of the sheet). A global label is a flag around its measured text
/// ([`kicad_global_label`]). `None` for the other kinds, which keep [`label_outline`].
pub fn kicad_label(l: &NetLabel, offset_ratio: f64) -> Option<(Vec<Point>, Text)> {
    kicad_label_with(l, offset_ratio, KICAD_PEN_MM as f32)
}

/// [`kicad_label`] on a sheet whose default line is `line` millimetres wide.
fn kicad_label_with(l: &NetLabel, offset_ratio: f64, line: f32) -> Option<(Vec<Point>, Text)> {
    let hier = matches!(l.kind, LabelKind::Hierarchical | LabelKind::SheetPin);
    if l.kind == LabelKind::Global {
        return Some(kicad_global_label_with(l, line));
    }
    if l.kind != LabelKind::Local && !hier {
        return None;
    }
    let h = l.text.style.height as f64;
    let axis = LabelAxis::of(l);
    let offset = h * if offset_ratio.is_finite() {
        offset_ratio.clamp(0.0, MAX_TEXT_OFFSET_RATIO)
    } else {
        KICAD_TEXT_OFFSET_RATIO
    };
    if !hier {
        let above = axis.point(0.0, offset + mm(KICAD_PEN_MM) as f64);
        return Some((Vec::new(), axis.text(l, above, VAlign::Bottom)));
    }
    let shape = match (l.kind, l.shape) {
        (LabelKind::SheetPin, LabelShape::Input) => LabelShape::Output,
        (LabelKind::SheetPin, LabelShape::Output) => LabelShape::Input,
        (_, s) => s,
    };
    // In half text heights, along the label and across it.
    let template: &[(f64, f64)] = match shape {
        LabelShape::Input => &[(0.0, 0.0), (1.0, -1.0), (2.0, -1.0), (2.0, 1.0), (1.0, 1.0)],
        LabelShape::Output => &[(2.0, 0.0), (1.0, -1.0), (0.0, -1.0), (0.0, 1.0), (1.0, 1.0)],
        LabelShape::Bidirectional | LabelShape::TriState => {
            &[(0.0, 0.0), (1.0, -1.0), (2.0, 0.0), (1.0, 1.0)]
        }
        _ => &[(0.0, -1.0), (2.0, -1.0), (2.0, 1.0), (0.0, 1.0)],
    };
    let half = h / 2.0;
    let flag = template
        .iter()
        .map(|&(along, across)| axis.point(along * half, across * half))
        .collect();
    let after = axis.point(h + offset, 0.0);
    Some((flag, axis.text(l, after, VAlign::Middle)))
}

/// The space KiCad leaves around a label's text, in text heights.
const KICAD_LABEL_MARGIN: f64 = 0.375;
/// How much further the text of a global label begins behind a nose, in text heights.
const KICAD_NOSE_CLEARANCE: f64 = 0.75;
/// How far below the axis of its flag the text of a global label is centred, in text heights.
const KICAD_LABEL_DROP: f64 = 0.0715;

/// A KiCad global label: the corners of its flag, and its text placed inside. The flag is a box
/// around the text, with a nose at the end where the signal enters (input), leaves (output) or
/// both (bidirectional, tri-state). It starts at the anchor and runs the way the label's angle
/// says. PV-DRAW-3.9 gives the measures.
pub fn kicad_global_label(l: &NetLabel) -> (Vec<Point>, Text) {
    kicad_global_label_with(l, KICAD_PEN_MM as f32)
}

/// [`kicad_global_label`] on a sheet whose default line is `line` millimetres wide.
fn kicad_global_label_with(l: &NetLabel, line: f32) -> (Vec<Point>, Text) {
    let h = l.text.style.height as f64;
    let margin = KICAD_LABEL_MARGIN * h;
    let nose = h / 2.0 + margin;
    let (enters, leaves) = match l.shape {
        LabelShape::Input => (true, false),
        LabelShape::Output => (false, true),
        LabelShape::Bidirectional | LabelShape::TriState => (true, true),
        _ => (false, false),
    };
    let (text_length, pen) = kicad_label_text_size(&l.text, line);
    let axis = LabelAxis::of(l);
    let box_start = if enters { nose } else { 0.0 };
    let box_end = box_start + text_length + 2.0 * margin + pen;
    let side = |across: f64| [box_start, box_end].map(|along| axis.point(along, across));
    let ([top_start, top_end], [low_start, low_end]) = (side(nose + pen), side(-nose - pen));
    let mut flag = vec![low_start, top_start, top_end, low_end];
    if leaves {
        flag.insert(3, axis.point(box_end + nose, 0.0));
    }
    if enters {
        flag.insert(1, axis.point(0.0, 0.0));
    }
    let clearance = if enters { KICAD_NOSE_CLEARANCE } else { 0.0 };
    let text_at = axis.point(margin + clearance * h, -KICAD_LABEL_DROP * h);
    (flag, axis.text(l, text_at, VAlign::Middle))
}

/// The length KiCad reserves for a label's text and the pen it writes it with, in nanometres.
/// Stroke text counts without the space after its last letter, a fifth of a glyph, and with
/// one and a half pens of air at either end.
fn kicad_label_text_size(text: &Text, line: f32) -> (f64, f64) {
    let anchor = Anchor {
        h: HAlign::Left,
        v: VAlign::Middle,
    };
    let prim = text_prim(text, 0.0, anchor, false);
    let widest = text
        .text
        .split('\n')
        .filter_map(|line| line_width(&prim, line))
        .fold(0.0_f32, f32::max);
    let widest = f64::from(widest) * 1e6;
    let style = &text.style;
    let pen = f64::from(kicad_text_pen(text, line)) * 1e6;
    if TextFont::of(style) == TextFont::Stroke {
        let glyph = if style.width > 0 {
            style.width
        } else {
            style.height
        };
        let gap = glyph as f64 / 5.0;
        ((widest - gap).max(0.0) + 3.0 * pen, pen)
    } else {
        (widest, pen)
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
        .unwrap_or_else(|| ((chars * h as f64 * 0.95).round() as Coord).saturating_add(h));
    let half = (h as f64 * 0.75).round() as Coord;
    let nose = half;
    let base = l.text.position;
    let dir = normalize_degrees(l.text.rotation);
    let local = |x: Coord, y: Coord| (base + Point::new(x, y)).rotated(base, dir);
    let (start_nose, end_nose) = match l.shape {
        LabelShape::Input => (true, false),
        LabelShape::Output => (false, true),
        LabelShape::Bidirectional | LabelShape::TriState => (true, true),
        _ => (false, false),
    };
    let x1 = if l.length.is_some() {
        len.saturating_sub(if end_nose { nose } else { 0 })
    } else {
        len.saturating_add(if start_nose { nose } else { 0 })
    };
    let mut pts = Vec::new();
    if start_nose {
        pts.push(local(0, 0));
        pts.push(local(nose, half));
    } else {
        pts.push(local(0, half));
    }
    if end_nose {
        pts.extend([
            local(x1, half),
            local(x1.saturating_add(nose), 0),
            local(x1, -half),
        ]);
    } else {
        pts.extend([local(x1, half), local(x1, -half)]);
    }
    pts.push(if start_nose {
        local(nose, -half)
    } else {
        local(0, -half)
    });
    let text_start = if start_nose {
        nose.saturating_add(h / 3)
    } else {
        h / 2
    };
    let mut t = l.text.clone();
    t.position = local(text_start, 0);
    t.rotation = dir;
    t.style.h_align = HAlign::Left;
    t.style.v_align = VAlign::Middle;
    Some((pts, t))
}

/// Identical artwork often repeats across symbol instances. Store the bytes
/// once so a viewer can also reuse the decoded texture across placements.
#[derive(Default)]
struct Pictures<'a> {
    index: std::collections::HashMap<(&'a str, &'a [u8]), usize>,
    images: Vec<Image>,
}

impl<'a> Pictures<'a> {
    fn place(&mut self, img: &'a SchImage) -> Prim {
        let image = *self.index.entry((&img.mime, &img.data)).or_insert_with(|| {
            self.images.push(Image {
                mime: img.mime.clone(),
                data: img.data.clone(),
            });
            self.images.len() - 1
        });
        Prim::Image {
            min: pt(img.min),
            max: pt(img.max),
            image,
            rotation: img.rotation as f32,
            opacity: img.effective_opacity() as f32,
        }
    }
}

/// One sheet as a single-layer drawing. Symbol bodies, pins and fields
/// have distinct [`Owner`] values so they can be selected independently.
///
/// Symbols show their own unit and designator ([`SchSymbol::unit`], [`SchSymbol::designator`]);
/// [`sheet_drawing_in`] draws one sheet instance of a sheet placed more than once.
///
/// [`SchSymbol::unit`]: ecad_model::schematic::SchSymbol::unit
/// [`SchSymbol::designator`]: ecad_model::schematic::SchSymbol::designator
pub fn sheet_drawing(sheet: &Sheet, theme: &SheetTheme) -> Drawing {
    sheet_drawing_in(sheet, "", theme)
}

/// `unit` of a library symbol as [`sheet_drawing`] draws it on a sheet without paper, for a library
/// browser. `None` when the symbol has no such unit. The symbol is `Owner::Symbol(0)`, and
/// `Owner::Pin` indexes the pins of the unit.
pub fn symbol_drawing(symbol: &SchSymbol, unit: u32, theme: &SheetTheme) -> Option<Drawing> {
    let shown = symbol.units().find(|u| u.unit == unit)?;
    let sheet = Sheet {
        symbols: vec![shown],
        ..Sheet::default()
    };
    Some(sheet_drawing(&sheet, theme))
}

/// Sheet instance `path` ([`ecad_model::schematic::SheetInstance::path`]) of `sheet` as a
/// single-layer drawing (KS20): each symbol shows the unit of that instance
/// ([`SchSymbol::graphics_in`], [`SchSymbol::pins_in`], the unit letter of
/// [`SchSymbol::unit_in`]) and its designator there ([`SchSymbol::designator_in`]). A path
/// no symbol lists (such as `""`) draws the symbols as stored, like [`sheet_drawing`].
/// `Owner::Pin { pin, .. }` indexes `pins_in(path)`, as `ecad_project::PinRef::pin` does.
///
/// [`SchSymbol::graphics_in`]: ecad_model::schematic::SchSymbol::graphics_in
/// [`SchSymbol::pins_in`]: ecad_model::schematic::SchSymbol::pins_in
/// [`SchSymbol::unit_in`]: ecad_model::schematic::SchSymbol::unit_in
/// [`SchSymbol::designator_in`]: ecad_model::schematic::SchSymbol::designator_in
pub fn sheet_drawing_in(sheet: &Sheet, path: &str, theme: &SheetTheme) -> Drawing {
    let mut b = B {
        theme,
        items: Vec::new(),
        theme_frame: None,
        label_offset_ratio: sheet.label_offset_ratio.unwrap_or(KICAD_TEXT_OFFSET_RATIO),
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
    if sheet.paper.is_some() && theme.page_frame {
        match theme.style {
            SheetStyle::KiCad => default_frame(&mut b, page, sheet, path),
            SheetStyle::Altium => altium_frame(&mut b, page, sheet, path),
        }
    }
    let mut pictures = Pictures::default();
    for img in &sheet.images {
        b.push(pictures.place(img), theme.note, None);
    }
    for harness in &sheet.harnesses {
        b.harness(harness);
    }
    for g in &sheet.graphics {
        b.graphic(g, theme.note, None);
    }
    for t in &sheet.texts {
        let mut t = Cow::Borrowed(t);
        let mut color = col(t.style.color, theme.note);
        if t.style.metrics == TextMetrics::Altium && is_special_string(&t.text) {
            match altium_special_string(&t.text, sheet, path) {
                Some(v) => t.to_mut().text = v,
                // Altium greys out a special string that names no parameter.
                None => color = UNRESOLVED_SPECIAL_STRING,
            }
        }
        b.text(&t, color, None);
    }
    for a in &sheet.areas {
        b.area(a);
    }
    for tb in &sheet.text_boxes {
        b.text_box(tb, theme.note, None);
    }
    for h in &sheet.hyperlinks {
        b.hyperlink(h);
    }
    let mut targets = crate::SelectionTargets::default();
    for (si, s) in sheet.sheet_symbols.iter().enumerate() {
        let min = s.position - Point::new(0, s.size.height);
        let max = s.position + Point::new(s.size.width, 0);
        targets.bodies.insert(
            Owner::SheetSymbol(si),
            Bounds {
                min: pt(min),
                max: pt(max),
            },
        );
        let shape = Shape::Rect {
            min,
            max,
            corner_radius: if theme.style == SheetStyle::Altium && s.device_sheet {
                mm(1.524).min(s.size.width.min(s.size.height).max(0) / 8)
            } else {
                0
            },
        };
        let fill = match s.fill {
            Fill::Color(c) if c.a > 0 => Some(Rgba::from(c)),
            Fill::Background => Some(theme.body_fill),
            Fill::Outline => Some(col(s.stroke.color, theme.sheet)),
            _ => None,
        };
        if let Some(color) = fill {
            for p in shape_prims(&shape, 0.0, true) {
                b.push(p, color, Some(Owner::SheetSymbol(si)));
            }
        }
        if s.device_sheet {
            b.device_mark(min, max, Owner::SheetSymbol(si));
        }
        let border = if s.stroke.is_none() {
            Vec::new()
        } else {
            shape_prims(&shape, width_or(s.stroke, theme.line), false)
        };
        for p in border {
            b.push_dashed(
                p,
                s.stroke.dash,
                col(s.stroke.color, theme.sheet),
                Some(Owner::SheetSymbol(si)),
            );
        }
        sheet_symbol_texts(&mut b, s, si);
        for (pi, p) in s.pins.iter().enumerate() {
            b.label(p, Owner::SheetPin { sheet: si, pin: pi });
        }
    }
    for (si, sym) in sheet.symbols.iter().enumerate() {
        let start = b.items.len();
        let (unit, designator, pins) = (
            sym.unit_in(path),
            sym.designator_in(path),
            sym.pins_in(path),
        );
        for g in sym.graphics_in(path) {
            b.graphic(g, theme.body, Some(Owner::Symbol(si)));
        }
        for img in &sym.images {
            b.push(pictures.place(img), theme.body, Some(Owner::Symbol(si)));
        }
        for tb in &sym.text_boxes {
            let mut tb = Cow::Borrowed(tb);
            if let Cow::Owned(text) = with_reference(&tb.text, designator) {
                tb.to_mut().text = text;
            }
            b.text_box(&tb, theme.body, Some(Owner::Symbol(si)));
        }
        let mut body = Bounds::EMPTY;
        for item in &b.items[start..] {
            if !matches!(item.prim, Prim::Text { .. }) {
                body.union(&item.bounds());
            }
        }
        if body.is_empty() {
            body.include(pt(sym.position));
        }
        targets.bodies.insert(Owner::Symbol(si), body);
        // Include visible pin geometry in the highlight only. Pin labels,
        // component fields and the gaps between pins are not body targets.
        let mut outline = body;
        for pin in pins.iter().filter(|p| !p.hidden) {
            outline.include(pt(pin.position));
            outline.include(pt(with_finite_direction(pin).body_end()));
        }
        if outline != body {
            targets.outlines.insert(Owner::Symbol(si), outline);
        }
        for (pi, p) in pins.iter().enumerate() {
            b.pin(
                p,
                Owner::Pin {
                    symbol: si,
                    pin: pi,
                },
            );
        }
        for (field, f) in sym.fields.iter().enumerate() {
            let owner = Some(Owner::Field { symbol: si, field });
            let c = match f.role {
                FieldRole::Reference => theme.reference,
                FieldRole::Value => theme.value,
                _ if f.name.is_empty() => theme.body,
                _ => theme.field,
            };
            // Parts drawn as several units show the unit letter after the designator (U2A,
            // U2B), as KiCad and Altium do: only when the part has more than one unit. Symbols
            // that merely share a designator (`R?`, duplicates) get no letter (D4-4).
            let multi = sym.unit_count > 1 || unit > 1;
            let reference = f.role == FieldRole::Reference && f.text.text == sym.designator;
            let mut t = with_reference(&f.text, designator);
            let annotated = reference && designator != sym.designator;
            let secondary = annotated && theme.style == SheetStyle::Altium;
            if annotated && !secondary {
                designator.clone_into(&mut t.to_mut().text);
            }
            let suffix = if multi && reference {
                unit_letters(unit)
            } else {
                String::new()
            };
            if !suffix.is_empty() {
                t.to_mut().text.push_str(&suffix);
            }
            if f.show_name && !f.name.is_empty() {
                // Altium SHOWNAME, KiCad show_name: the name before the value (AS17).
                let shown = format!("{}: {}", f.name, t.text);
                t.to_mut().text = shown;
            }
            if let Some(prim) = b.sheet_text(&t, false, false) {
                let physical =
                    secondary.then(|| physical_reference(&prim, &format!("{designator}{suffix}")));
                b.push(prim, col(t.style.color, c), owner);
                if let Some(extra) = physical {
                    b.push(extra, ALTIUM_SECONDARY, owner);
                }
            }
        }
        if theme.mark_unfitted && sym.states_in(path).dnp {
            // Dim just this placement, including its fields. Do not extend the cross
            // to long values, or recolour wires that pass through the symbol.
            for item in &mut b.items[start..] {
                let [r, g, blue, a] = item.color.unwrap_or(theme.body).0;
                let grey = (u16::from(r) + u16::from(g) + u16::from(blue)) / 3;
                let shade = u16::midpoint(grey, 300).min(235) as u8;
                item.color = Some(Rgba([shade, shade, shade, a]));
            }
            let Bounds {
                min: [x0, y0],
                max: [x1, y1],
            } = outline.expand(0.35);
            for (left, right) in [(y0, y1), (y1, y0)] {
                b.push(
                    Prim::Stroke {
                        points: vec![[x0, left], [x1, right]],
                        width: 0.38,
                        closed: false,
                    },
                    Rgba::hex(0xff_0000),
                    Some(Owner::Symbol(si)),
                );
            }
        }
    }
    // Altium draws wires over ports: a wire's round end overlaps the port it lands on.
    let under_wires = |l: &NetLabel| {
        theme.style == SheetStyle::Altium
            && l.kind == LabelKind::Global
            && l.text.style.metrics == TextMetrics::Altium
            && !l.graphics.is_empty()
    };
    for (li, l) in sheet
        .labels
        .iter()
        .enumerate()
        .filter(|(_, l)| under_wires(l))
    {
        b.label(l, Owner::Label(li));
    }
    for (wi, w) in sheet.wires.iter().enumerate() {
        if w.points.len() >= 2 && !w.stroke.is_none() {
            b.push_dashed(
                Prim::Stroke {
                    points: w.points.iter().map(|p| pt(*p)).collect(),
                    width: width_or(w.stroke, theme.line),
                    closed: false,
                },
                w.stroke.dash,
                col(w.stroke.color, theme.wire),
                Some(Owner::Wire(wi)),
            );
        }
    }
    // Bus entries and buses keep their line style, as wires do (D5-8).
    for w in sheet.bus_entries.iter().filter(|w| !w.stroke.is_none()) {
        b.push_dashed(
            Prim::Stroke {
                points: w.points.iter().map(|p| pt(*p)).collect(),
                width: width_or(w.stroke, theme.line),
                closed: false,
            },
            w.stroke.dash,
            col(w.stroke.color, theme.wire),
            None,
        );
    }
    for w in sheet.buses.iter().filter(|w| !w.stroke.is_none()) {
        b.push_dashed(
            Prim::Stroke {
                points: w.points.iter().map(|p| pt(*p)).collect(),
                // An explicit width is drawn as stored; the default bus is twice the default
                // line (KiCad: 12 mil against 6 mil).
                width: width_or(w.stroke, 2.0 * theme.line),
                closed: false,
            },
            w.stroke.dash,
            col(w.stroke.color, theme.bus),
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
            &[*p - Point::new(s, s), *p + Point::new(s, s)],
            theme.no_connect,
            theme.line,
            None,
        );
        b.polyline(
            &[*p - Point::new(s, -s), *p + Point::new(s, -s)],
            theme.no_connect,
            theme.line,
            None,
        );
    }
    for (li, l) in sheet
        .labels
        .iter()
        .enumerate()
        .filter(|(_, l)| !under_wires(l))
    {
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
    layer.grid = (sheet.visible_grid.filter(|&v| v > 0)).map(|pitch| Grid::new(len(pitch)));
    let frame = if sheet.paper.is_some() {
        page
    } else {
        let mut c = layer.bounds();
        if c.is_empty() {
            c = page;
        }
        c.expand(5.0)
    };
    let paper = sheet
        .background
        .filter(|c| theme.sheet_background && c.a > 0)
        .map_or(theme.background, Rgba::from);
    // With a workspace colour, the paper is a sheet laid on it.
    let (background, substrate) = match theme.workspace.filter(|_| sheet.paper.is_some()) {
        Some(around) => {
            let Bounds {
                min: [x0, y0],
                max: [x1, y1],
            } = page;
            let ring = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
            (around, Some((vec![ring], paper)))
        }
        None => (paper, None),
    };
    Drawing {
        targets,
        layers: vec![layer],
        frame,
        background,
        substrate,
        substrate_regions: Vec::new(),
        mirrored: false,
        images: pictures.images,
    }
}

/// A KiCad symbol text with `${REFERENCE}`, in any case, replaced by the designator. A reader
/// leaves the variable in when the designator depends on the sheet instance.
fn with_reference<'a>(t: &'a Text, designator: &str) -> Cow<'a, Text> {
    const VARIABLE: &str = "${REFERENCE}";
    if t.style.metrics != TextMetrics::KiCad {
        return Cow::Borrowed(t);
    }
    let mut out = String::new();
    let mut done = 0;
    for (at, _) in t.text.match_indices("${") {
        let end = at + VARIABLE.len();
        if t.text
            .get(at..end)
            .is_some_and(|name| name.eq_ignore_ascii_case(VARIABLE))
        {
            out.push_str(&t.text[done..at]);
            out.push_str(designator);
            done = end;
        }
    }
    if done == 0 {
        return Cow::Borrowed(t);
    }
    out.push_str(&t.text[done..]);
    Cow::Owned(Text {
        text: out,
        ..t.clone()
    })
}

/// Altium puts the physical reference in parentheses beside the logical one.
/// Use the displayed text's local axes and advance, including any unit suffix.
fn physical_reference(logical: &Prim, name: &str) -> Prim {
    let mut extra = logical.clone();
    if let Prim::Text {
        text,
        position,
        height,
        width,
        rotation,
        anchor,
        fit,
        ..
    } = &mut extra
    {
        let advance = line_width(logical, text).unwrap_or_default();
        let dx = *height * 0.28
            + advance
                * match anchor.h {
                    HAlign::Left => 1.0,
                    HAlign::Center => 0.5,
                    HAlign::Right => 0.0,
                };
        let dy = *height
            * match anchor.v {
                VAlign::Bottom => 0.45,
                VAlign::Middle => -0.05,
                VAlign::Top => -0.55,
            };
        let (sin, cos) = rotation.to_radians().sin_cos();
        position[0] += dx * cos - dy * sin;
        position[1] += dx * sin + dy * cos;
        *anchor = Anchor {
            h: HAlign::Left,
            v: VAlign::Bottom,
        };
        *text = format!("({name})");
        *height *= 0.6;
        *width *= 0.6;
        *fit = 0.0;
    }
    extra
}

/// The name and file name of a hierarchical sheet symbol, where each tool puts them.
fn sheet_symbol_texts(b: &mut B<'_>, s: &SheetSymbol, si: usize) {
    let th = b.theme;
    let owner = Some(Owner::SheetSymbol(si));
    let mk = |text: String, position: Point, v_align: VAlign| Text {
        text,
        position,
        rotation: 0.0,
        style: ecad_model::geometry::TextStyle {
            height: mm(1.27),
            width: mm(1.27),
            h_align: HAlign::Left,
            v_align,
            ..Default::default()
        },
        visible: true,
    };
    let top = s.position.y;
    let bottom = top.saturating_sub(s.size.height);
    let x = s.position.x;
    let kicad = th.style == SheetStyle::KiCad;
    // Placed texts from the source win; otherwise each tool's default spot.
    let mut name = s.name_text.clone().unwrap_or_else(|| {
        let y = if kicad {
            top.saturating_add(mm(0.2))
        } else {
            top.saturating_add(mm(0.25) + if s.file_name.is_empty() { 0 } else { mm(3.81) })
        };
        let mut text = mk(s.name.clone(), Point::new(x, y), VAlign::Bottom);
        text.style.bold = !kicad;
        text
    });
    let mut file = s.file_text.clone().unwrap_or_else(|| {
        if kicad {
            mk(
                s.file_name.clone(),
                Point::new(x, bottom.saturating_sub(mm(0.2))),
                VAlign::Top,
            )
        } else {
            mk(
                s.file_name.clone(),
                Point::new(x, top.saturating_add(mm(0.25))),
                VAlign::Bottom,
            )
        }
    });
    // Altium places the default filename anchor directly on the line.
    // Leave room for descenders while preserving the title spacing.
    if th.style == SheetStyle::Altium
        && file.position.y == top
        && file.style.v_align == VAlign::Bottom
    {
        file.position.y = file.position.y.saturating_add(mm(0.42));
        if name.position.y == top.saturating_add(mm(2.54)) {
            name.position.y = name.position.y.saturating_add(mm(0.42));
        }
    }
    let name_color = col(name.style.color, th.sheet_name);
    let file_color = col(file.style.color, th.sheet_file);
    if s.name_text.is_some() {
        b.text(&name, name_color, owner);
    } else {
        b.drawn_text(&name, name_color, owner, false);
    }
    if s.file_text.is_some() {
        b.text(&file, file_color, owner);
    } else {
        b.drawn_text(&file, file_color, owner, false);
    }
}

/// Altium's colour for a special string it cannot interpret.
const UNRESOLVED_SPECIAL_STRING: Rgba = Rgba::hex(0x80_80_80);

/// `=Name`: a whole text that names one parameter, which Altium replaces when shown.
fn is_special_string(text: &str) -> bool {
    text.strip_prefix('=')
        .map(str::trim)
        .is_some_and(|name| !name.is_empty() && !name.contains(char::is_whitespace))
}

/// The value of the Altium sheet parameter `name` in sheet instance `path`, `None` when it is
/// missing or empty. The canonical key comes first: a reader stores the resolved value there and
/// keeps the source parameter, which may be an expression (`Title` = `=ProjectTitle`), beside it.
fn altium_parameter<'a>(sheet: &'a Sheet, path: &str, name: &str) -> Option<&'a str> {
    let entries = &sheet.title_block;
    let get = |key: &str| entries.get(key).map(String::as_str);
    let resolved = match name.to_ascii_lowercase().as_str() {
        "sheetnumber" => sheet.page_number_in(path),
        "sheettotal" => get("sheet_count"),
        "companyname" => get("company"),
        "documentnumber" => get("document_number"),
        "drawnby" => get("drawn_by"),
        same => get(same),
    };
    let set = |v: &&str| !v.is_empty();
    resolved
        .filter(set)
        .or_else(|| get(name).filter(set))
        .or_else(|| {
            entries
                .iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
                .find(set)
        })
}

/// The value of an Altium special string such as `=Title` or `=DocumentName`: a sheet
/// parameter of that name, or one the sheet itself knows.
fn altium_special_string(text: &str, sheet: &Sheet, path: &str) -> Option<String> {
    if !is_special_string(text) {
        return None;
    }
    let name = text[1..].trim();
    // `*` (not set) is shown as it is.
    let param = altium_parameter(sheet, path, name).map(str::to_owned);
    param.or_else(|| match name.to_ascii_lowercase().as_str() {
        "documentname" | "documentfullpathandname" => Some(sheet.file_name.clone()),
        // Built-ins of managed items, which a plain document is not.
        "item" => Some("Item not interpreted".to_owned()),
        "itemrevision" => Some("ItemRevision not interpreted".to_owned()),
        "itemandrevision" => Some("ItemAndRevision not interpreted".to_owned()),
        _ => None,
    })
}

/// A frame text: `baseline` is where the glyphs sit (Y up).
#[expect(
    clippy::too_many_arguments,
    reason = "where the text stands and each part of its look"
)]
fn frame_text(
    b: &mut B<'_>,
    text: &str,
    at: [f32; 2],
    height: f32,
    h: HAlign,
    v: VAlign,
    pen: f32,
    bold: bool,
    italic: bool,
    font: TextFont,
) {
    if text.is_empty() {
        return;
    }
    let color = b.theme_frame.unwrap_or(b.theme.frame);
    b.push(
        Prim::Text {
            metrics: if font == TextFont::Stroke {
                TextMetrics::KiCad
            } else {
                TextMetrics::Altium
            },
            text: text.to_owned(),
            position: at,
            height,
            rotation: 0.0,
            anchor: Anchor { h, v },
            mirrored: false,
            bold,
            italic,
            font,
            width: height,
            thickness: pen,
            fit: 0.0,
            net_bars: false,
            line_spacing: 1.0,
            kicad_em: false,
        },
        color,
        None,
    );
}

fn rect_pts(a: [f32; 2], c: [f32; 2]) -> Vec<[f32; 2]> {
    vec![a, [c[0], a[1]], c, [a[0], c[1]]]
}

fn frame_line(b: &mut B<'_>, points: Vec<[f32; 2]>, closed: bool, width: f32) {
    let color = b.theme_frame.unwrap_or(b.theme.frame);
    b.push(
        Prim::Stroke {
            points,
            width,
            closed,
        },
        color,
        None,
    );
}

/// ISO and ANSI paper names by size, for the title block; any other size is `User`.
fn paper_name(page: Bounds) -> &'static str {
    let [w, h] = page.size();
    let (w, h) = (w.max(h), w.min(h));
    let sizes = [
        ("A5", 210.0, 148.0),
        ("A4", 297.0, 210.0),
        ("A3", 420.0, 297.0),
        ("A2", 594.0, 420.0),
        ("A1", 841.0, 594.0),
        ("A0", 1189.0, 841.0),
        ("A", 279.4, 215.9),
        ("B", 431.8, 279.4),
        ("C", 558.8, 431.8),
        ("D", 863.6, 558.8),
        ("E", 1117.6, 863.6),
        ("USLegal", 355.6, 215.9),
    ];
    sizes
        .iter()
        .find(|(_, sw, sh)| (w - sw).abs() < 1.5 && (h - sh).abs() < 1.5)
        .map_or("User", |(n, _, _)| n)
}

/// The page margin of the default frame, the strip that holds its zone marks, and the length
/// of a zone, in millimetres.
const FRAME_MARGIN: f32 = 10.0;
const FRAME_STRIP: f32 = 2.0;
const FRAME_ZONE: f32 = 50.0;
/// The shortest zone with room for its name, millimetres.
const FRAME_SHORTEST_NAMED: f32 = 5.0;
/// Line width of the default frame and its title block, millimetres.
const FRAME_PEN: f32 = 0.1524;

/// The frame of a sheet in the KiCad style: a double border with a strip of zone marks between its
/// lines, columns numbered from the left and rows lettered from the top, and a title block in the
/// lower right corner. A sheet with settings of its own ([`Sheet::frame`]) can leave out either
/// and choose the colour.
fn default_frame(b: &mut B<'_>, page: Bounds, sheet: &Sheet, path: &str) {
    if let Some(color) = sheet.frame.and_then(|f| f.color) {
        b.theme_frame = Some(Rgba::from(color));
    }
    let asked = |part: fn(&PageFrame) -> bool| sheet.frame.as_ref().is_none_or(part);
    if asked(|f| f.border) {
        default_border(b, page);
    }
    if asked(|f| f.title_block) {
        let inner = FRAME_MARGIN + FRAME_STRIP;
        let corner = [page.max[0] - inner, page.min[1] + inner];
        let room = page.size().map(|side| side - 2.0 * inner);
        title_block(b, corner, room, &title_rows(page, sheet, path));
    }
    b.theme_frame = None;
}

/// The border of [`default_frame`] with its zones.
fn default_border(b: &mut B<'_>, page: Bounds) {
    let inset = |d: f32| {
        rect_pts(
            [page.min[0] + d, page.min[1] + d],
            [page.max[0] - d, page.max[1] - d],
        )
    };
    let inner = FRAME_MARGIN + FRAME_STRIP;
    let [w, h] = page.size();
    // A border needs room between its opposite sides.
    let fits = |d: f32| 2.0 * d < w.min(h);
    for d in [FRAME_MARGIN, inner].into_iter().filter(|d| fits(*d)) {
        frame_line(b, inset(d), true, FRAME_PEN);
    }
    if !fits(inner) {
        return;
    }
    // A point `s` along a side of the page and `d` inwards from it.
    let (lo, hi) = (page.min, page.max);
    let top = |s: f32, d: f32| [lo[0] + s, hi[1] - d];
    let bottom = |s: f32, d: f32| [lo[0] + s, lo[1] + d];
    let left = |s: f32, d: f32| [lo[0] + d, hi[1] - s];
    let right = |s: f32, d: f32| [hi[0] - d, hi[1] - s];
    frame_zones(b, w, [&top, &bottom], |i| (i + 1).to_string());
    frame_zones(b, h, [&left, &right], |i| {
        char::from(b'A' + (i % 26) as u8).to_string()
    });
}

/// Marks the zones along two opposite sides of a page, `length` long: a tick between two zones
/// and a name in the middle of each. The last zone may be shorter; a very short one has no name.
fn frame_zones(
    b: &mut B<'_>,
    length: f32,
    sides: [&dyn Fn(f32, f32) -> [f32; 2]; 2],
    name: impl Fn(usize) -> String,
) {
    let end = length - FRAME_MARGIN;
    // Bounded, since a caller may give any paper size.
    let zones = ((end - FRAME_MARGIN) / FRAME_ZONE).ceil() as usize;
    for i in 0..zones.min(MAX_FRAME_ZONES as usize) {
        let start = FRAME_MARGIN + FRAME_ZONE * i as f32;
        let zone = FRAME_ZONE.min(end - start);
        let middle = start + zone / 2.0;
        for side in sides {
            if i > 0 {
                let tick = [0.0, FRAME_STRIP].map(|d| side(start, FRAME_MARGIN + d));
                frame_line(b, tick.to_vec(), false, FRAME_PEN);
            }
            if zone >= FRAME_SHORTEST_NAMED {
                frame_text(
                    b,
                    &name(i),
                    side(middle, FRAME_MARGIN + FRAME_STRIP / 2.0),
                    1.3,
                    HAlign::Center,
                    VAlign::Middle,
                    FRAME_PEN,
                    false,
                    false,
                    TextFont::Stroke,
                );
            }
        }
    }
}

/// A row of the default title block, from its left edge to its right.
struct TitleRow {
    height: f32,
    /// Letter height of its values, millimetres.
    letters: f32,
    bold: bool,
    cells: Vec<TitleCell>,
}

struct TitleCell {
    /// Part of the block's width.
    share: f32,
    caption: &'static str,
    value: String,
}

/// What the default title block says, from top to bottom. The company and the comments have a
/// row only when there is something to put in it.
fn title_rows(page: Bounds, sheet: &Sheet, path: &str) -> Vec<TitleRow> {
    let entry = |key: &str| sheet.title_block.get(key).cloned().unwrap_or_default();
    let cell = |share: f32, caption: &'static str, value: String| TitleCell {
        share,
        caption,
        value,
    };
    let row = |cells: Vec<TitleCell>| TitleRow {
        height: 7.0,
        letters: 1.8,
        bold: false,
        cells,
    };
    let sheet_path = if path == "/" {
        "/"
    } else {
        sheet.display_path_in(path)
    };
    let page_number = match (sheet.page_number_in(path), entry("sheet_count")) {
        (Some(number), count) if !count.is_empty() => format!("{number} / {count}"),
        (number, _) => number.unwrap_or_default().to_owned(),
    };
    let optional = (1..=9)
        .map(|i| ("Note", entry(&format!("comment{i}"))))
        .chain([("Company", entry("company"))]);
    let mut rows: Vec<TitleRow> = optional
        .filter(|(_, value)| !value.is_empty())
        .map(|(caption, value)| row(vec![cell(1.0, caption, value)]))
        .collect();
    rows.push(TitleRow {
        height: 10.0,
        letters: 3.0,
        bold: true,
        cells: vec![cell(1.0, "Title", entry("title"))],
    });
    rows.push(row(vec![
        cell(0.7, "Sheet", sheet_path.to_owned()),
        cell(0.3, "Date", entry("date")),
    ]));
    rows.push(row(vec![
        cell(0.5, "File", sheet.file_name.clone()),
        cell(0.2, "Revision", entry("revision")),
        cell(0.15, "Size", paper_name(page).to_owned()),
        cell(0.15, "Page", page_number),
    ]));
    rows
}

/// Draws a title block as a ruled table with its lower right corner at `corner`, no larger than
/// `room`: rows at the top that do not fit are left out. In each cell a small caption stands
/// over the value, whose letters shrink when it is too long.
fn title_block(b: &mut B<'_>, corner: [f32; 2], room: [f32; 2], rows: &[TitleRow]) {
    const WIDTH: f32 = 100.0;
    const PADDING: f32 = 1.0;
    if room[0] <= 2.0 * PADDING {
        return;
    }
    let width = WIDTH.min(room[0]);
    let left = corner[0] - width;
    let mut bottom = corner[1];
    let one_high = StrokeStyle {
        height: 1.0,
        width: 1.0,
        thickness: 0.0,
        bold: false,
        italic: false,
        mirrored: false,
        rotation: 0.0,
        anchor: Anchor {
            h: HAlign::Left,
            v: VAlign::Bottom,
        },
        metrics: TextMetrics::KiCad,
        fit: 0.0,
        line_spacing: 1.0,
    };
    for row in rows.iter().rev() {
        let top = bottom + row.height;
        if top > corner[1] + room[1] {
            break;
        }
        let mut x = left;
        for cell in &row.cells {
            let right = x + width * cell.share;
            frame_line(b, rect_pts([x, bottom], [right, top]), true, FRAME_PEN);
            frame_text(
                b,
                cell.caption,
                [x + PADDING, top - 0.6],
                1.1,
                HAlign::Left,
                VAlign::Top,
                0.1,
                false,
                false,
                TextFont::Stroke,
            );
            let value = cell
                .value
                .replace("\r\n", " ")
                .replace(['\n', '\r', '\t'], " ");
            // The width of the value in letter heights, as drawn: without its markup.
            let long = crate::font::line_width(&value, &one_high);
            let letters = row.letters.min((right - x - 2.0 * PADDING) / long.max(1.0));
            if letters > 0.0 {
                frame_text(
                    b,
                    &value,
                    [x + PADDING, bottom + 0.8],
                    letters,
                    HAlign::Left,
                    VAlign::Bottom,
                    letters / if row.bold { 7.0 } else { 10.0 },
                    row.bold,
                    false,
                    TextFont::Stroke,
                );
            }
            x = right;
        }
        bottom = top;
    }
}

/// Altium's sheet border with its reference zone strip, and the standard title block when
/// the sheet turns it on.
fn altium_frame(b: &mut B<'_>, page: Bounds, sheet: &Sheet, path: &str) {
    let frame = sheet.frame.unwrap_or(PageFrame {
        border: true,
        title_block: false,
        zones_x: 4,
        zones_y: 4,
        margin: mm(5.08),
        color: None,
        text_height: 0,
        text_font: None,
    });
    if let Some(c) = frame.color {
        b.theme_frame = Some(Rgba::from(c));
    }
    let lw = 0.127;
    // Altium letters the zones and its standard title block in the sheet's system font, by
    // default 10 point Times New Roman.
    let serif = frame.text_font.map_or(TextFont::Serif, TextFont::from);
    let text_height = if frame.text_height > 0 {
        len(frame.text_height)
    } else {
        ALTIUM_SYSTEM_FONT_CAP
    };
    let m = len(frame.margin).max(1.0);
    let (lo, hi) = (page.min, page.max);
    let (ilo, ihi) = ([lo[0] + m, lo[1] + m], [hi[0] - m, hi[1] - m]);
    if frame.border {
        frame_line(b, rect_pts(lo, hi), true, lw);
        frame_line(b, rect_pts(ilo, ihi), true, lw);
        let zh = text_height;
        // A corrupt file can ask for billions of zones (D4-13).
        let nx = frame.zones_x.clamp(1, MAX_FRAME_ZONES);
        let zw = (hi[0] - lo[0]) / nx as f32;
        for i in 0..nx {
            let x0 = lo[0] + zw * i as f32;
            if i > 0 {
                frame_line(b, vec![[x0, lo[1]], [x0, ilo[1]]], false, lw);
                frame_line(b, vec![[x0, ihi[1]], [x0, hi[1]]], false, lw);
            }
            let n = (i + 1).to_string();
            for y in [lo[1] + m / 2.0, hi[1] - m / 2.0] {
                frame_text(
                    b,
                    &n,
                    [x0 + zw / 2.0, y],
                    zh,
                    HAlign::Center,
                    VAlign::Middle,
                    0.0,
                    false,
                    false,
                    serif,
                );
            }
        }
        let ny = frame.zones_y.clamp(1, MAX_FRAME_ZONES);
        let zv = (hi[1] - lo[1]) / ny as f32;
        for i in 0..ny {
            // Zone A is at the top.
            let y1 = hi[1] - zv * i as f32;
            if i > 0 {
                frame_line(b, vec![[lo[0], y1], [ilo[0], y1]], false, lw);
                frame_line(b, vec![[ihi[0], y1], [hi[0], y1]], false, lw);
            }
            let l = char::from(b'A' + (i % 26) as u8).to_string();
            for x in [lo[0] + m / 2.0, hi[0] - m / 2.0] {
                frame_text(
                    b,
                    &l,
                    [x, y1 - zv / 2.0],
                    zh,
                    HAlign::Center,
                    VAlign::Middle,
                    0.0,
                    false,
                    false,
                    serif,
                );
            }
        }
    }
    if frame.title_block {
        altium_title_block(b, [ihi[0], ilo[1]], sheet, path, text_height, serif);
    }
    b.theme_frame = None;
}

/// Cap height of Altium's default system font, 10 point Times New Roman (an em of 90 mil).
const ALTIUM_SYSTEM_FONT_CAP: f32 = 90.0 * 0.0254 * 0.662;

/// Most zones drawn along one side of a sheet frame (Altium or KiCad).
const MAX_FRAME_ZONES: u32 = 512;

/// Altium's "Standard" title block, 350 x 80 sheet units, against the lower right corner.
fn altium_title_block(
    b: &mut B<'_>,
    [right, bottom]: [f32; 2],
    sheet: &Sheet,
    path: &str,
    height: f32,
    font: TextFont,
) {
    let u = 0.254; // One Altium sheet unit (10 mil) in millimetres.
    let lw = 0.127;
    let at = |x: f32, y: f32| [right - (350.0 - x) * u, bottom + y * u];
    frame_line(b, rect_pts(at(0.0, 0.0), at(350.0, 80.0)), true, lw);
    for y in [50.0, 20.0, 10.0] {
        frame_line(b, vec![at(0.0, y), at(350.0, y)], false, lw);
    }
    frame_line(b, vec![at(50.0, 20.0), at(50.0, 50.0)], false, lw);
    frame_line(b, vec![at(250.0, 20.0), at(250.0, 50.0)], false, lw);
    frame_line(b, vec![at(200.0, 0.0), at(200.0, 20.0)], false, lw);
    let tb = |name: &str| altium_parameter(sheet, path, name).unwrap_or_default();
    let label = |b: &mut B<'_>, s: &str, x: f32, y: f32| {
        frame_text(
            b,
            s,
            at(x, y),
            height,
            HAlign::Left,
            VAlign::Bottom,
            0.0,
            false,
            false,
            font,
        );
    };
    label(b, "Title", 5.0, 70.0);
    label(b, tb("Title"), 25.0, 55.0);
    label(b, "Size", 5.0, 42.0);
    label(b, "Number", 55.0, 42.0);
    label(b, tb("DocumentNumber"), 60.0, 25.0);
    label(b, "Revision", 255.0, 42.0);
    label(b, tb("Revision"), 260.0, 25.0);
    label(b, "Date:", 5.0, 12.0);
    label(b, tb("Date"), 40.0, 12.0);
    label(b, "Sheet", 205.0, 12.0);
    label(b, "of", 285.0, 12.0);
    label(b, tb("SheetNumber"), 245.0, 12.0);
    label(b, tb("SheetTotal"), 305.0, 12.0);
    label(b, "File:", 5.0, 2.0);
    label(b, &sheet.file_name, 40.0, 2.0);
    label(b, "Drawn By:", 205.0, 2.0);
    label(b, tb("DrawnBy"), 255.0, 2.0);
}
