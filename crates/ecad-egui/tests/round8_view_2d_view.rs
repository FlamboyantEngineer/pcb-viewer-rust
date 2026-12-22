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

/// PV-V2D-2: Shift turns the wheel sideways, up and down in the KiCad scheme.
#[test]
fn shift_and_wheel_pan_in_the_direction_of_the_scheme() {
    for navigation in NavigationScheme::ALL {
        let mut h = Host::default();
        let mut v = view(fixture::kicad_sheet());
        v.navigation = navigation;
        h.pointer(400.0, 300.0);
        h.settle(&mut v);
        let before = v.camera;
        h.modifiers = Modifiers::SHIFT;
        h.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 5.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::SHIFT,
        });
        h.show(&mut v, &Highlight::default());
        let moved = [
            v.camera.center[0].to_bits() != before.center[0].to_bits(),
            v.camera.center[1].to_bits() != before.center[1].to_bits(),
        ];
        let want = [
            navigation != NavigationScheme::KiCad,
            navigation == NavigationScheme::KiCad,
        ];
        assert_eq!(moved, want, "{navigation:?}");
        assert_eq!(v.camera.scale.to_bits(), before.scale.to_bits());
    }
}

/// PV-V2D-2.2: keys typed in a text field are not for the view under the pointer.
#[test]
fn typing_in_a_text_field_leaves_the_view_alone() {
    let mut h = Host::default();
    let mut v = view(fixture::kicad_sheet());
    let mut typed = String::new();
    let mut frame = |h: &mut Host, v: &mut DrawingView, focus: bool| {
        h.run(|ui| {
            egui::Panel::left("side").exact_size(200.0).show(ui, |ui| {
                let field = ui.text_edit_singleline(&mut typed);
                if focus {
                    field.request_focus();
                }
            });
            v.show(ui, &Highlight::default(), &[]);
        });
    };
    h.pointer(500.0, 300.0);
    for i in 0..4 {
        frame(&mut h, &mut v, i == 2);
    }
    v.camera.center[0] += 5.0;
    let before = v.camera;
    h.events.push(Event::Text("-".into()));
    for key in [
        Key::Minus,
        Key::Plus,
        Key::Equals,
        Key::Home,
        Key::ArrowLeft,
    ] {
        h.key(key);
        frame(&mut h, &mut v, false);
        assert_eq!(v.camera, before, "{key:?}");
    }
    assert_eq!(typed, "-");
}

/// PV-V2D-2.2: the view under the pointer takes a key, the one with the focus too, and no view
/// Ctrl and plus.
#[test]
fn keys_go_to_the_view_under_the_pointer_or_with_the_focus_and_not_with_ctrl() {
    let mut h = Host::default();
    let mut a = view(fixture::kicad_sheet());
    let mut b = view(fixture::kicad_sheet());
    let mut frame = |h: &mut Host| {
        h.run(|ui| {
            egui::Panel::left("a").exact_size(400.0).show(ui, |ui| {
                a.show(ui, &Highlight::default(), &[]);
            });
            b.show(ui, &Highlight::default(), &[]);
        });
        [a.camera.scale, b.camera.scale]
    };
    for _ in 0..3 {
        frame(&mut h);
    }
    h.pointer(200.0, 300.0);
    frame(&mut h);
    let before = frame(&mut h);
    h.key(Key::Plus);
    let after = frame(&mut h);
    let ratio = [after[0] / before[0], after[1] / before[1]];
    assert!((ratio[0] - 1.25).abs() < 1e-3, "{ratio:?}");
    assert!((ratio[1] - 1.0).abs() < 1e-6, "neither: {ratio:?}");
    for pressed in [true, false] {
        h.button(200.0, 300.0, pressed);
        frame(&mut h);
    }
    h.pointer(600.0, 300.0);
    let before = frame(&mut h);
    h.key(Key::Plus);
    let after = frame(&mut h);
    let ratio = [after[0] / before[0], after[1] / before[1]];
    assert!((ratio[0] - 1.25).abs() < 1e-3, "with the focus: {ratio:?}");
    assert!(
        (ratio[1] - 1.25).abs() < 1e-3,
        "under the pointer: {ratio:?}"
    );
    h.modifiers = Modifiers::COMMAND | Modifiers::CTRL;
    h.key(Key::Minus);
    let shortcut = frame(&mut h);
    assert!((shortcut[1] / after[1] - 1.0).abs() < 1e-6, "{shortcut:?}");
}

/// PV-V2D-2.2: the arrow keys do not move the keyboard focus out of a focused view.
#[test]
fn arrow_keys_pan_and_keep_the_focus_in_the_view() {
    let mut h = Host::default();
    let mut v = view(fixture::kicad_sheet());
    let mut deleted = 0;
    let mut frame = |h: &mut Host| {
        h.run(|ui| {
            egui::Panel::left("side").exact_size(200.0).show(ui, |ui| {
                ui.add_space(250.0);
                deleted += usize::from(ui.button("Delete").clicked());
            });
            v.show(ui, &Highlight::default(), &[]);
        });
        v.camera.center[0]
    };
    h.pointer(500.0, 300.0);
    for _ in 0..3 {
        frame(&mut h);
    }
    for pressed in [true, false] {
        h.button(500.0, 300.0, pressed);
        frame(&mut h);
    }
    let mut x = vec![frame(&mut h)];
    for _ in 0..3 {
        h.key(Key::ArrowLeft);
        x.push(frame(&mut h));
    }
    assert!(x.windows(2).all(|w| w[1] < w[0]), "{x:?}");
    // The view that has the focus takes the keys with the pointer elsewhere too.
    h.pointer(100.0, 590.0);
    frame(&mut h);
    let away = frame(&mut h);
    h.key(Key::ArrowLeft);
    assert!(frame(&mut h) < away);
    h.key(Key::Enter);
    frame(&mut h);
    frame(&mut h);
    drop(frame);
    assert_eq!(deleted, 0, "Enter pressed the button beside the view");
}

/// PV-V2D-1.2: camera requests made before a frame are carried out in it, the last one last.
#[test]
fn camera_requests_hold_before_the_first_frame_and_after_fit() {
    let d = Arc::new(fixture::board_view_drawing(Side::Top));
    let none = Highlight::default();
    let mut h = Host::default();
    let mut v = DrawingView::new(Arc::clone(&d));
    assert!((v.zoom_factor() - 1.0).abs() < 1e-6);
    v.focus(&TARGET);
    h.show(&mut v, &none);
    assert_eq!(v.camera.center, TARGET.center(), "before the first frame");
    let first = v.camera;
    v.fit();
    v.focus(&TARGET);
    h.show(&mut v, &none);
    assert_eq!(v.camera, first, "after fit");
    v.fit();
    v.set_zoom_factor(4.0);
    h.show(&mut v, &none);
    assert!((v.zoom_factor() - 4.0).abs() < 1e-3, "{}", v.zoom_factor());
    assert_eq!(v.camera.center, d.frame.center());
    v.focus(&TARGET);
    v.fit();
    h.show(&mut v, &none);
    assert!((v.zoom_factor() - 1.0).abs() < 1e-3, "fit came last");

    let mut v = DrawingView::new(d);
    v.set_zoom_factor(4.0);
    h.show(&mut v, &none);
    assert!((v.zoom_factor() - 4.0).abs() < 1e-3, "{}", v.zoom_factor());
}

/// PV-V2D-1.1: a placeholder without a frame does not use up the first fit.
#[test]
fn a_view_that_starts_empty_fits_the_first_real_drawing() {
    let mut h = Host::default();
    let mut v = view(drawing(LayerKind::Copper, Vec::new()));
    h.show(&mut v, &Highlight::default());
    let real = Item::new(area(1000.0, -900.0, 1100.0, -800.0));
    v.set_drawing(Arc::new(drawing(LayerKind::Copper, vec![real])));
    h.show(&mut v, &Highlight::default());
    assert_eq!(v.camera.center, [1050.0, -850.0]);
}

/// PV-V2D-2.3: a fit may leave the zoom range; the next zoom step still goes its own way.
#[test]
fn zooming_from_a_fit_outside_the_range_never_jumps_back() {
    for size in [0.005, 20_000.0] {
        let mut h = Host::default();
        let body = Item::new(area(0.0, 0.0, size, size));
        let mut v = view(drawing(LayerKind::Schematic, vec![body]));
        h.pointer(400.0, 300.0);
        h.show(&mut v, &Highlight::default());
        let mut zoom = |v: &mut DrawingView, by: f32| {
            let before = v.camera.scale;
            h.events.push(Event::Zoom(by));
            h.show(v, &Highlight::default());
            v.camera.scale / before
        };
        let inwards = zoom(&mut v, 1.1);
        assert!((1.0..1.11).contains(&inwards), "{size}: in {inwards}");
        let out = zoom(&mut v, 0.9);
        assert!((0.89..=1.0).contains(&out), "{size}: out {out}");
    }
}

#[test]
fn a_zoom_factor_that_is_no_number_is_ignored() {
    let mut h = Host::default();
    let mut v = view(fixture::board_view_drawing(Side::Top));
    h.show(&mut v, &Highlight::default());
    let before = v.camera;
    for factor in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        v.set_zoom_factor(factor);
        assert_eq!(v.camera, before);
    }
    v.set_zoom_factor(0.0);
    assert!(v.camera.scale > 0.0);
}

/// PV-V2D-1.6: a selection box ends with the view it was started in.
#[test]
fn a_selection_box_does_not_outlive_hiding_the_view() {
    for hidden in [true, false] {
        let mut h = Host::default();
        let mut v = view(fixture::board_view_drawing(Side::Top));
        v.navigation = NavigationScheme::KiCad;
        let none = Highlight::default();
        h.pointer(300.0, 200.0);
        h.settle(&mut v);
        h.button(300.0, 200.0, true);
        h.show(&mut v, &none);
        h.pointer(340.0, 240.0);
        h.show(&mut v, &none);
        if hidden {
            h.run(|_| {});
        }
        h.button(340.0, 240.0, false);
        if hidden {
            h.run(|_| {});
        }
        let (events, _) = h.show_with(&mut v, &none, &[]);
        assert_eq!(events.boxed.is_none(), hidden, "{:?}", events.boxed);
    }
}

/// PV-DRAW-1.2: a fill hides the text and the thin lines that come before it, at any zoom.
#[test]
fn later_fills_hide_earlier_text_and_hairlines() {
    let ink = |item: Item, c: u32| item.color(Some(Rgba::hex(c)));
    let label = |y: f64, font| text_item(&text("HHHH", p(5.0, y), 5.0, font, VAlign::Middle));
    let line = |y: f32| {
        Item::new(Prim::Stroke {
            points: vec![[2.0, y], [58.0, y]],
            width: 0.15,
            closed: false,
        })
    };
    let d = drawing(
        LayerKind::Schematic,
        vec![
            ink(line(5.0), 0x00_00ff),
            ink(label(15.0, None), 0x00_ff00),
            ink(label(30.0, Some("Arial")), 0xff_0000),
            ink(Item::new(area(0.0, 0.0, 60.0, 40.0)), 0xff_ff00),
            // What comes after the fill stays on it.
            ink(line(35.0), 0x00_ffff),
        ],
    );
    for scale in [4.0, 12.0] {
        let mut h = Host::default();
        let mut v = view(d.clone());
        h.settle(&mut v);
        v.camera.scale = scale;
        let t = h.show(&mut v, &Highlight::default());
        let of =
            |rgb: [u8; 3]| uncovered(&t, |t| t.color.a() > 0 && t.color.to_array()[..3] == rgb);
        for (what, rgb) in [
            ("line", [0, 0, 255]),
            ("stroke text", [0, 255, 0]),
            ("outline text", [255, 0, 0]),
        ] {
            let (seen, all) = of(rgb);
            assert!(all > 0, "{what} at {scale} is not drawn at all");
            assert_eq!(seen, 0, "{what} at {scale}: {seen} of {all} on top");
        }
        let (seen, all) = of([0, 255, 255]);
        assert!(seen > 0, "line on the fill: {seen} of {all}");
    }
}

#[test]
fn a_filled_symbol_hides_the_note_under_it() {
    let mut sheet = Sheet {
        symbols: vec![symbol(p(0.0, 0.0), p(40.0, 40.0), Fill::Background)],
        ..Sheet::default()
    };
    let note = text("NOTE", p(5.0, 30.0), 3.0, Some("Arial"), VAlign::Middle);
    sheet.texts.push(note);
    let t = Host::default().settle(&mut kicad_view(&sheet, SelectionLook::KiCad));
    let (seen, all) = uncovered(&t, |t| t.glyph);
    assert!(all > 0 && seen == 0, "{seen} of {all}");
}

/// PV-V2D-3.2: selecting never hides what lies on or in the selected body.
#[test]
fn kicad_selection_keeps_text_in_the_body() {
    let sheet = Sheet {
        symbols: vec![valued_symbol(Some("Arial"), p(5.0, 20.0))],
        ..Sheet::default()
    };
    let mut h = Host::default();
    let mut v = kicad_view(&sheet, SelectionLook::KiCad);
    let plain = uncovered(&h.settle(&mut v), |t| t.glyph);
    let selected = h.show(&mut v, &select(Owner::Symbol(0)));
    assert!(plain.0 > 0);
    assert_eq!(uncovered(&selected, |t| t.glyph), plain);
    // The body itself is lit.
    let at = v.camera.to_screen(window(), [35.0, 5.0]);
    let body = stack(&selected, at);
    let before = stack(&h.show(&mut v, &Highlight::default()), at);
    assert_ne!(body.last(), before.last(), "lit body");
}

#[test]
fn kicad_selection_keeps_what_an_outer_symbol_encloses() {
    let inner = symbol(p(10.0, 10.0), p(20.0, 20.0), Fill::Background);
    for (fill, first) in [
        (Fill::None, true),
        (Fill::None, false),
        (Fill::Background, false),
    ] {
        // The outer symbol before or after the inner one.
        let outer = symbol(p(0.0, 0.0), p(40.0, 40.0), fill);
        let (symbols, index) = if first {
            (vec![inner.clone(), outer], 1)
        } else {
            (vec![outer, inner.clone()], 0)
        };
        let mut sheet = Sheet {
            symbols,
            ..Sheet::default()
        };
        sheet.wires.push(Wire {
            points: vec![p(20.0, 15.0), p(35.0, 15.0)],
            ..Wire::default()
        });
        let mut h = Host::default();
        let mut v = kicad_view(&sheet, SelectionLook::KiCad);
        let plain = h.settle(&mut v);
        let selected = h.show(&mut v, &select(Owner::Symbol(index)));
        let top = |t: &[Tri], at: Pt| stack(t, v.camera.to_screen(window(), at)).pop();
        for (what, at) in [("inner body", [12.0, 14.0]), ("wire", [30.0, 15.0])] {
            assert_eq!(top(&selected, at), top(&plain, at), "{what}, {fill:?}");
        }
        let empty = [35.0, 30.0];
        assert_ne!(top(&selected, empty), top(&plain, empty), "body lit");
    }
}

/// PV-V2D-3.1: `dim_others` leaves the selection at full strength on a sheet.
#[test]
fn dimming_a_sheet_spares_the_selection() {
    for look in LOOKS {
        for font in [None, Some("Arial")] {
            let mut other = valued_symbol(None, p(5.0, 60.0));
            other.graphics[0].shape = Shape::Rect {
                min: p(50.0, 0.0),
                max: p(60.0, 10.0),
                corner_radius: 0,
            };
            other.fields.clear();
            let sheet = Sheet {
                symbols: vec![valued_symbol(font, p(5.0, 60.0)), other],
                ..Sheet::default()
            };
            let mut h = Host::default();
            let mut v = kicad_view(&sheet, look);
            let plain = h.settle(&mut v);
            let mut dimmed = select(Owner::Symbol(0));
            dimmed.dim_others = true;
            let t = h.show(&mut v, &dimmed);
            let has = |t: &[Tri], c: Color32| t.iter().any(|t| t.color == c);
            // The value's ink (its first uncovered glyph, or the field colour).
            let ink = Color32::from_rgb(0x00, 0x64, 0x64);
            assert!(has(&plain, ink), "{look:?} {font:?}: no value drawn");
            assert!(has(&t, ink), "{look:?} {font:?}: the value is dimmed");
            let top = |t: &[Tri], at: Pt| stack(t, v.camera.to_screen(window(), at)).pop();
            if look != SelectionLook::KiCad {
                let bodies: Vec<_> = stack(&t, v.camera.to_screen(window(), [20.0, 10.0]));
                let full = top(&plain, [20.0, 10.0]).expect("a body");
                assert!(bodies.contains(&full), "{look:?}: {bodies:?}");
            }
            let there = top(&t, [54.0, 7.0]).expect("the other body");
            assert!(!there.is_opaque(), "{look:?}: the rest is dimmed");
            // Net ids mean nothing on a sheet.
            let nets = Highlight {
                nets: BTreeSet::from([1]),
                dim_others: true,
                ..Highlight::default()
            };
            let t = h.show(&mut v, &nets);
            assert_eq!(t.len(), plain.len());
            assert!(t.iter().zip(&plain).all(|(a, b)| a.color == b.color));
        }
    }
}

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

/// PV-V2D-3.2: knockout text of a selected part stays cut out of its plate.
#[test]
fn knockout_text_stays_open_in_a_selected_part() {
    let mut b = fixture::board(2, 1);
    let i = b
        .texts
        .iter()
        .position(|t| t.text.style.font.is_none() && t.component == Some(1))
        .expect("a designator");
    b.texts[i].knockout = true;
    b.texts[i].text.style.height = mm(3.0);
    b.texts[i].text.text = "HH".into();
    let d = board_drawing(&b, &BoardOptions::default());
    let glyph = (d.layers.iter().flat_map(|l| &l.items))
        .find(|it| it.clear)
        .and_then(|it| it.prim.stroke_text())
        .map(|t| {
            let s = &t.strokes[0];
            [
                f32::midpoint(s[0][0], s[1][0]),
                f32::midpoint(s[0][1], s[1][1]),
            ]
        })
        .expect("a cut-out glyph");
    for look in [SelectionLook::KiCad, SelectionLook::Altium] {
        let mut h = Host::default();
        let mut v = view(d.clone());
        v.selection_look = look;
        let plain = h.settle(&mut v);
        let selected = h.show(&mut v, &select(Owner::Component(1)));
        let at = v.camera.to_screen(window(), glyph);
        let (before, mut after) = (stack(&plain, at), stack(&selected, at));
        // Altium's veil lies over the whole footprint.
        after.retain(|c| *c != Color32::from_rgba_premultiplied(0x80, 0x80, 0x80, 0x80));
        assert_eq!(after, before, "{look:?}");
        assert_ne!(plain.len(), selected.len(), "{look:?}: something is lit");
    }
}

/// PV-V2D-3.2: Altium's look marks a dashed wire on its vertices, as a solid one.
#[test]
fn a_dashed_wire_has_grips_on_its_vertices_only() {
    let straight = vec![p(0.0, 0.0), p(100.0, 0.0)];
    let bent = vec![p(0.0, 0.0), p(60.0, 0.0), p(60.0, 41.3), p(97.0, 70.0)];
    for points in [straight, bent] {
        for dash in [
            Dash::Solid,
            Dash::Dash,
            Dash::Dot,
            Dash::DashDot,
            Dash::DashDotDot,
        ] {
            let wire = Wire {
                points: points.clone(),
                stroke: Stroke {
                    dash,
                    ..Stroke::default()
                },
            };
            let sheet = Sheet {
                wires: vec![wire],
                ..Sheet::default()
            };
            let mut v = view(sheet_drawing(&sheet, &SheetTheme::altium()));
            v.selection_look = SelectionLook::Altium;
            let mut h = Host::default();
            h.settle(&mut v);
            let out = h.run(|ui| {
                v.show(ui, &select(Owner::Wire(0)), &[]);
            });
            let grips: Vec<Pos2> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.fill == Color32::from_rgb(0, 220, 220) => {
                        Some(r.rect.center())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(grips.len(), points.len(), "{dash:?}: {grips:?}");
            for (grip, want) in grips.iter().zip(&points) {
                let at = v.camera.to_screen(window(), ecad_draw::pt(*want));
                // The last mark may end a gap (four pens) short of the wire's end.
                let slack = 1.2 * v.camera.scale;
                assert!(grip.distance(at) <= slack, "{dash:?}: {grip:?} {at:?}");
            }
        }
    }
}

/// PV-V2D-4.2: an empty first line takes its place like any other line.
#[test]
fn an_empty_first_line_keeps_the_place_of_the_others() {
    for (metrics, font) in [
        (TextMetrics::Altium, "Times New Roman"),
        (TextMetrics::KiCad, "Arial"),
    ] {
        for align in [VAlign::Top, VAlign::Middle, VAlign::Bottom] {
            let bottom = |s: &str| {
                let mut t = text(s, Point::new(0, 0), 5.0, Some(font), align);
                t.style.metrics = metrics;
                let mut d = drawing(LayerKind::Schematic, vec![text_item(&t)]);
                d.frame = Bounds {
                    min: [-30.0, -30.0],
                    max: [30.0, 30.0],
                };
                let mut v = view(d);
                let drawn = Host::default().settle(&mut v);
                let y = drawn
                    .iter()
                    .filter(|t| t.glyph)
                    .flat_map(|t| t.at)
                    .map(|p| p.y)
                    .fold(f32::MIN, f32::max);
                y / v.camera.scale
            };
            let off = bottom("\nH\nH") - bottom("H\nH\nH");
            assert!(off.abs() < 0.05, "{metrics:?} {align:?}: {off} mm");
        }
    }
}

#[test]
fn outline_text_stays_when_zoomed_far_in() {
    let logo = text(
        "LOGO",
        Point::new(0, 0),
        10.0,
        Some("Arial"),
        VAlign::Middle,
    );
    let mut v = view(drawing(LayerKind::Schematic, vec![text_item(&logo)]));
    let mut h = Host::default();
    h.settle(&mut v);
    v.camera.center = [7.0, 0.0];
    for scale in [100.0, 140.0, 145.0, 400.0, 5000.0] {
        v.camera.scale = scale;
        let out = h.run(|ui| {
            v.show(ui, &Highlight::default(), &[]);
        });
        let texts = out
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, egui::Shape::Text(_)))
            .count();
        assert_eq!(texts, 1, "at {scale} points per millimetre");
    }
}

/// PV-V2D-3.4: a marker without a place is neither drawn nor hit.
#[test]
fn an_overlay_without_a_place_is_not_hit() {
    let mut h = Host::default();
    let mut v = view(fixture::board_view_drawing(Side::Top));
    let plain = h.settle(&mut v);
    let nowhere = [
        OverlayKind::Zone(Bounds::EMPTY),
        OverlayKind::Zone(Bounds {
            min: [0.0, 0.0],
            max: [f32::INFINITY, 1.0],
        }),
        OverlayKind::Point([f32::NAN, 0.0]),
    ];
    for kind in nowhere {
        let overlay = Overlay {
            kind,
            color: Color32::RED,
            label: Some("1".into()),
            active: false,
        };
        let shown = std::slice::from_ref(&overlay);
        let (_, t) = h.show_with(&mut v, &Highlight::default(), shown);
        assert_eq!(t.len(), plain.len(), "{kind:?} is drawn");
        assert!(!v.hit_overlay(&overlay, v.camera.center), "{kind:?}");
    }
}

#[test]
fn the_tag_of_a_zone_is_sized_by_characters() {
    let mut h = Host::default();
    let mut v = view(fixture::board_view_drawing(Side::Top));
    h.settle(&mut v);
    let width = |label: &str| {
        let overlay = Overlay {
            kind: OverlayKind::Zone(Bounds {
                min: [10.0, 10.0],
                max: [12.0, 12.0],
            }),
            color: Color32::RED,
            label: Some(label.into()),
            active: false,
        };
        let from = v.camera.to_screen(window(), [10.0, 12.0]) - vec2(0.0, 10.0);
        (0..200)
            .take_while(|&i| {
                let at = v.camera.to_world(window(), from + vec2(i as f32, 0.0));
                v.hit_overlay(&overlay, at)
            })
            .count()
    };
    assert_eq!(width("éàü"), width("abc"));
    assert_eq!(width("電源線"), width("abc"));
    assert!(width("abcd") > width("abc"));
}

/// PV-V2D-3.2: Altium's box fits the text once the bundled font is in use.
#[cfg(feature = "liberation-fonts")]
#[test]
fn altium_box_follows_the_text_when_the_fonts_arrive() {
    let mut value = text(
        "WWW",
        p(5.0, 20.0),
        3.0,
        Some("Times New Roman"),
        VAlign::Middle,
    );
    value.style.metrics = TextMetrics::Altium;
    let mut s = valued_symbol(None, p(0.0, 0.0));
    s.graphics.clear();
    s.fields[0].text = value;
    let sheet = Sheet {
        symbols: vec![s],
        ..Sheet::default()
    };
    let mut v = view(sheet_drawing(&sheet, &SheetTheme::altium()));
    v.selection_look = SelectionLook::Altium;
    let field = select(Owner::Field {
        symbol: 0,
        field: 0,
    });
    let mut h = Host::default();
    for frame in 0..4 {
        let out = h.run(|ui| {
            v.show(ui, &field, &[]);
        });
        let (mut dashes, mut ink) = (Rect::NOTHING, Rect::NOTHING);
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == Color32::from_rgb(0, 230, 0) =>
                {
                    for p in points {
                        dashes.extend_with(*p);
                    }
                }
                egui::Shape::Text(t) => ink = ink.union(t.visual_bounding_rect()),
                _ => {}
            }
        }
        let margin = dashes.width() - ink.width();
        assert!((margin - 4.0).abs() < 0.5, "frame {frame}: {margin}");
    }
}

/// PV-V2D-3.2: a via is on every copper layer and is still marked once.
#[test]
fn a_selected_via_is_filled_once() {
    let mut b = fixture::board(2, 1);
    b.copper_layer_count = 8;
    let at = ecad_draw::pt(b.vias[0].position);
    let mut h = Host::default();
    let mut v = view(board_drawing(&b, &BoardOptions::default()));
    let mut coats = |v: &mut DrawingView| {
        let plain = h.settle(v);
        let selected = h.show(v, &select(Owner::Via(0)));
        let over = v.camera.to_screen(window(), [at[0] + 0.03, at[1] + 0.02]);
        stack(&selected, over).len() - stack(&plain, over).len()
    };
    assert_eq!(coats(&mut v), 1);
    // With only the holes shown, the hole is what is marked.
    let keys: Vec<String> = v.drawing().layers.iter().map(|l| l.key.clone()).collect();
    for key in keys {
        let shown = key == "holes";
        v.visible.insert(key, shown);
    }
    assert_eq!(coats(&mut v), 1, "holes only");
}
