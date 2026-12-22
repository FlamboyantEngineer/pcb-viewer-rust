//! Corner cases of the 2D view: input, camera requests, drawing order and selection looks.
//! What is drawn is judged on the tessellated triangles in paint order.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{
    Anchor, Bounds, DrawLayer, Drawing, Item, LayerKind, Owner, Prim, Pt, Rgba, SelectionTargets,
};
use ecad_egui::{
    DrawingView, Highlight, NavigationScheme, Overlay, OverlayKind, SelectionLook, ViewEvents,
};
use ecad_model::geometry::{
    Dash, Fill, HAlign, Point, Shape, Stroke, Text, TextMetrics, TextStyle, VAlign, mm,
};
use ecad_model::layer::Side;
use ecad_model::schematic::{Field, FieldRole, SchGraphic, SchSymbol, Sheet, Wire};
use egui::{Color32, Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, pos2, vec2};
use fixture::p;

const SIZE: Vec2 = vec2(800.0, 600.0);
const LOOKS: [SelectionLook; 3] = [
    SelectionLook::Markers,
    SelectionLook::KiCad,
    SelectionLook::Altium,
];

fn window() -> Rect {
    Rect::from_min_size(Pos2::ZERO, SIZE)
}

/// A headless egui context with a clock, modifiers and the events of the next frame.
#[derive(Default)]
struct Host {
    ctx: egui::Context,
    modifiers: Modifiers,
    time: f64,
    events: Vec<Event>,
}

impl Host {
    fn run(&mut self, mut ui_fn: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        self.time += 0.016;
        self.events
            .insert(0, Event::ModifiersChanged(self.modifiers));
        let input = egui::RawInput {
            screen_rect: Some(window()),
            events: std::mem::take(&mut self.events),
            time: Some(self.time),
            ..egui::RawInput::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| ui_fn(ui));
        out.textures_delta.clear();
        out
    }

    fn show_with(
        &mut self,
        v: &mut DrawingView,
        h: &Highlight,
        overlays: &[Overlay],
    ) -> (ViewEvents, Vec<Tri>) {
        let mut events = ViewEvents::default();
        let out = self.run(|ui| events = v.show(ui, h, overlays));
        let prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        (events, triangles(&prims))
    }

    fn show(&mut self, v: &mut DrawingView, h: &Highlight) -> Vec<Tri> {
        self.show_with(v, h, &[]).1
    }

    /// Shows the view until its fonts are in use.
    fn settle(&mut self, v: &mut DrawingView) -> Vec<Tri> {
        for _ in 0..3 {
            self.show(v, &Highlight::default());
        }
        self.show(v, &Highlight::default())
    }

    fn pointer(&mut self, x: f32, y: f32) {
        self.events.push(Event::PointerMoved(pos2(x, y)));
    }

    fn button(&mut self, x: f32, y: f32, pressed: bool) {
        self.events.push(Event::PointerButton {
            pos: pos2(x, y),
            button: PointerButton::Primary,
            pressed,
            modifiers: self.modifiers,
        });
    }

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: self.modifiers,
            });
        }
    }
}

/// One drawn triangle.
struct Tri {
    at: [Pos2; 3],
    color: Color32,
    /// Part of a glyph (textured).
    glyph: bool,
}

impl Tri {
    fn contains(&self, p: Pos2) -> bool {
        let side = |a: Pos2, b: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        let [a, b, c] = self.at;
        let s = [side(a, b), side(b, c), side(c, a)];
        s.iter().all(|v| *v > 0.0) || s.iter().all(|v| *v < 0.0)
    }

    fn middle(&self) -> Pos2 {
        let [a, b, c] = self.at;
        ((a.to_vec2() + b.to_vec2() + c.to_vec2()) / 3.0).to_pos2()
    }
}

fn triangles(prims: &[egui::ClippedPrimitive]) -> Vec<Tri> {
    let mut out = Vec::new();
    for prim in prims {
        let egui::epaint::Primitive::Mesh(m) = &prim.primitive else {
            continue;
        };
        for t in m.indices.chunks(3) {
            let v = [0, 1, 2].map(|k| m.vertices[t[k] as usize]);
            out.push(Tri {
                at: v.map(|v| v.pos),
                color: v[0].color,
                glyph: v[0].uv != v[1].uv || v[0].uv != v[2].uv,
            });
        }
    }
    out
}

/// The colours drawn at a point, back to front.
fn stack(t: &[Tri], at: Pos2) -> Vec<Color32> {
    t.iter()
        .filter(|t| t.contains(at))
        .map(|t| t.color)
        .collect()
}

/// How many triangles that `pick` accepts no later opaque plain triangle hides, and how
/// many there are.
fn uncovered(t: &[Tri], pick: impl Fn(&Tri) -> bool) -> (usize, usize) {
    let picked: Vec<usize> = (0..t.len()).filter(|&i| pick(&t[i])).collect();
    let seen = picked
        .iter()
        .filter(|&&i| {
            let at = t[i].middle();
            !t[i + 1..]
                .iter()
                .any(|over| !over.glyph && over.color.is_opaque() && over.contains(at))
        })
        .count();
    (seen, picked.len())
}

fn drawing(kind: LayerKind, items: Vec<Item>) -> Drawing {
    let mut layer = DrawLayer::new("l", "l", kind, Rgba::hex(0xc0_2020), true);
    layer.items = items;
    Drawing {
        targets: SelectionTargets::default(),
        frame: layer.bounds(),
        layers: vec![layer],
        background: Rgba::hex(0xff_ffff),
        substrate: None,
        substrate_regions: Vec::new(),
        mirrored: false,
        images: Vec::new(),
    }
}

fn view(d: Drawing) -> DrawingView {
    DrawingView::new(Arc::new(d))
}

fn kicad_view(sheet: &Sheet, look: SelectionLook) -> DrawingView {
    let mut v = view(sheet_drawing(sheet, &SheetTheme::kicad()));
    v.selection_look = look;
    v
}

fn area(x0: f32, y0: f32, x1: f32, y1: f32) -> Prim {
    Prim::Fill {
        rings: vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]],
    }
}

fn text(s: &str, at: Point, height: f64, font: Option<&str>, v: VAlign) -> Text {
    Text {
        text: s.into(),
        position: at,
        rotation: 0.0,
        visible: true,
        style: TextStyle {
            height: mm(height),
            font: font.map(Into::into),
            h_align: HAlign::Left,
            v_align: v,
            metrics: TextMetrics::KiCad,
            ..TextStyle::default()
        },
    }
}

fn text_item(t: &Text) -> Item {
    let anchor = Anchor {
        h: t.style.h_align,
        v: t.style.v_align,
    };
    Item::new(ecad_draw::text_prim(t, 0.0, anchor, false))
}

/// A symbol at (20, 20) with a rectangular body from `min` to `max`.
fn symbol(min: Point, max: Point, fill: Fill) -> SchSymbol {
    SchSymbol {
        designator: "U1".into(),
        position: p(20.0, 20.0),
        graphics: vec![SchGraphic {
            shape: Shape::Rect {
                min,
                max,
                corner_radius: 0,
            },
            stroke: Stroke::default(),
            fill,
        }],
        ..SchSymbol::default()
    }
}

/// A filled symbol with its value inside the body.
fn valued_symbol(font: Option<&str>, at: Point) -> SchSymbol {
    let mut s = symbol(p(0.0, 0.0), p(40.0, 40.0), Fill::Background);
    s.fields.push(Field {
        name: "Value".into(),
        role: FieldRole::Value,
        text: text("STM32F4", at, 3.0, font, VAlign::Middle),
        show_name: false,
    });
    s
}

fn select(owner: Owner) -> Highlight {
    Highlight {
        selected: BTreeSet::from([owner]),
        ..Highlight::default()
    }
}

const TARGET: Bounds = Bounds {
    min: [50.0, 30.0],
    max: [51.0, 31.0],
};

#[test]
fn a_net_id_far_above_the_board_is_harmless_on_the_gpu_path() {
    let mut h = Host::default();
    let mut v = view(fixture::board_view_drawing(Side::Top));
    v.set_gpu(true);
    let far = Highlight {
        nets: BTreeSet::from([1, 1_000_000_000_000, usize::MAX]),
        ..Highlight::default()
    };
    h.show(&mut v, &far);
    assert!(v.gpu());
}
