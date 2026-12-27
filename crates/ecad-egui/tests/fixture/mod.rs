//! Drawings and a headless egui harness shared by the view tests.
#![allow(dead_code, missing_docs, reason = "each test file uses its own part")]

pub mod host;

use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{DrawLayer, Drawing, Item, LayerKind, Prim, Rgba};
use ecad_model::Board;
use ecad_model::board::{BoardText, Component, Pad, PadShape, TextRole, Track, Via, ViaProtection};
use ecad_model::geometry::{Contour, HAlign, Point, Shape, Size, Text, TextStyle, VAlign, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::schematic::{Pin, SchSymbol, Sheet, Wire};

pub fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

fn text(s: &str, at: Point, height: f64, font: Option<&str>) -> Text {
    Text {
        text: s.into(),
        position: at,
        rotation: 0.0,
        style: TextStyle {
            height: mm(height),
            font: font.map(Into::into),
            h_align: HAlign::Center,
            v_align: VAlign::Middle,
            ..TextStyle::default()
        },
        visible: true,
    }
}

/// A board of `cols` x `rows` two-pad parts joined by tracks, with stroke and outline text.
pub fn board(cols: usize, rows: usize) -> Board {
    let mut b = Board::default();
    let (w, h) = (cols as f64 * 6.0 + 4.0, rows as f64 * 5.0 + 4.0);
    b.outlines.push(Contour::rect(p(0.0, 0.0), p(w, h)));
    b.copper_layer_count = 2;
    for r in 0..rows {
        let net = b.intern_net(&format!("N{r}"));
        for c in 0..cols {
            let (x, y) = (3.0 + c as f64 * 6.0, 3.0 + r as f64 * 5.0);
            let ci = b.components.len();
            b.components.push(Component {
                designator: format!("R{ci}"),
                position: p(x + 1.0, y),
                side: if (r + c) % 5 == 0 {
                    Side::Bottom
                } else {
                    Side::Top
                },
                ..Component::default()
            });
            for (i, dx) in [0.0, 2.0].into_iter().enumerate() {
                b.pads.push(Pad {
                    component: Some(ci),
                    number: format!("{}", i + 1),
                    position: p(x + dx, y),
                    shape: if i == 0 {
                        PadShape::Rect
                    } else {
                        PadShape::Circle
                    },
                    size: Size::new(mm(1.0), mm(1.2)),
                    copper: Some(LayerSpan {
                        from: Layer::TOP_COPPER,
                        to: Layer::TOP_COPPER,
                    }),
                    mask: [true, false],
                    net: Some(net),
                    ..Pad::default()
                });
            }
            b.tracks.push(Track {
                layer: if c % 2 == 0 {
                    Layer::TOP_COPPER
                } else {
                    Layer::BOTTOM_COPPER
                },
                width: mm(0.25),
                shape: Shape::Line {
                    start: p(x + 2.0, y),
                    end: p(x + 6.0, y),
                },
                net: Some(net),
                component: None,
                id: None,
            });
            if c % 3 == 0 {
                b.vias.push(Via {
                    position: p(x + 4.0, y),
                    diameter: mm(0.6),
                    drill: mm(0.3),
                    span: LayerSpan::THROUGH,
                    net: Some(net),
                    mask: [ecad_model::board::ViaMask::Covered; 2],
                    layer_diameters: Vec::new(),
                    protection: ViaProtection::default(),
                    component: None,
                    id: None,
                });
            }
            b.texts.push(BoardText {
                layer: Layer::Silkscreen(Side::Top),
                text: text(&format!("R{ci}"), p(x + 1.0, y + 1.6), 0.8, None),
                role: TextRole::Designator,
                component: Some(ci),
                knockout: false,
                frame: None,
                id: None,
            });
            b.texts.push(BoardText {
                layer: Layer::Silkscreen(Side::Top),
                text: text("10k", p(x + 1.0, y - 1.6), 0.7, Some("Arial")),
                role: TextRole::Value,
                component: Some(ci),
                knockout: false,
                frame: None,
                id: None,
            });
        }
    }
    b
}

/// The board drawing plus a layer with clear-polarity items, hairlines and outline circles.
pub fn board_view_drawing(side: Side) -> Drawing {
    let mut d = board_drawing(
        &board(12, 8),
        &BoardOptions {
            side,
            ..BoardOptions::default()
        },
    );
    let mut l = DrawLayer::new(
        "extra",
        "Extra",
        LayerKind::Other,
        Rgba::hex(0x30_80c0),
        true,
    );
    l.items.push(Item::new(Prim::Fill {
        rings: vec![vec![[2.0, 2.0], [20.0, 2.0], [20.0, 12.0], [2.0, 12.0]]],
    }));
    let mut clear = Item::new(Prim::Circle {
        center: [8.0, 6.0],
        radius: 2.0,
        width: 0.0,
    });
    clear.clear = true;
    l.items.push(clear);
    l.items.push(Item::new(Prim::Stroke {
        points: vec![[1.0, 1.0], [30.0, 20.0], [40.0, 5.0]],
        width: 0.02,
        closed: false,
    }));
    l.items.push(Item::new(Prim::Circle {
        center: [30.0, 30.0],
        radius: 3.0,
        width: 0.03,
    }));
    d.layers.insert(d.layers.len() - 1, l);
    d
}

/// A KiCad sheet with symbols, pins, wires and an overbarred pin name, in stroke text.
pub fn kicad_sheet() -> Drawing {
    sheet_drawing(&sheet("demo.kicad_sch"), &SheetTheme::kicad())
}

/// The same sheet in Altium's style, with outline (serif) text.
pub fn altium_sheet() -> Drawing {
    let mut s = sheet("demo.SchDoc");
    s.frame = Some(ecad_model::schematic::PageFrame {
        border: true,
        title_block: true,
        zones_x: 4,
        zones_y: 4,
        margin: mm(5.08),
        color: None,
        text_height: 0,
        text_font: None,
    });
    for t in &mut s.texts {
        t.style.font = Some("Times New Roman".into());
        t.style.metrics = ecad_model::geometry::TextMetrics::Altium;
        t.style.v_align = VAlign::Bottom;
    }
    sheet_drawing(&s, &SheetTheme::altium())
}

fn sheet(file: &str) -> Sheet {
    let mut s = Sheet {
        name: "root".into(),
        file_name: file.into(),
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Sheet::default()
    };
    s.title_block.insert("title".into(), "Demo".into());
    for i in 0..30 {
        let (x, y) = (
            30.0 + f64::from(i % 6) * 40.0,
            30.0 + f64::from(i / 6) * 30.0,
        );
        s.symbols.push(SchSymbol {
            designator: format!("U{i}"),
            pins: (0..4)
                .map(|k| Pin {
                    number: format!("{}", k + 1),
                    name: if k == 0 {
                        "~{RESET}".into()
                    } else {
                        format!("P{k}")
                    },
                    position: p(x, y + f64::from(k) * 2.54),
                    length: mm(2.54),
                    show_number: true,
                    show_name: true,
                    number_size: mm(1.27),
                    name_size: mm(1.27),
                    ..Pin::default()
                })
                .collect(),
            ..SchSymbol::default()
        });
        s.wires.push(Wire {
            points: vec![p(x, y), p(x - 10.0, y), p(x - 10.0, y + 12.0)],
            ..Wire::default()
        });
        s.texts
            .push(text(&format!("Note {i}"), p(x + 8.0, y - 4.0), 1.5, None));
    }
    s
}

/// A headless egui context that shows a view in a fixed 800 x 600 window.
pub struct Harness {
    pub ctx: egui::Context,
    events: Vec<egui::Event>,
}

impl Default for Harness {
    fn default() -> Self {
        Self::new()
    }
}

impl Harness {
    pub fn new() -> Self {
        Self {
            ctx: egui::Context::default(),
            events: Vec::new(),
        }
    }

    pub fn hover(&mut self, x: f32, y: f32) {
        self.events
            .push(egui::Event::PointerMoved(egui::pos2(x, y)));
    }

    pub fn click(&mut self, x: f32, y: f32) {
        let pos = egui::pos2(x, y);
        self.events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            self.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }

    /// Presses or releases the primary button at a point.
    pub fn primary(&mut self, x: f32, y: f32, pressed: bool) {
        self.events.push(egui::Event::PointerButton {
            pos: egui::pos2(x, y),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }

    /// Any event for the next frame.
    pub fn event(&mut self, event: egui::Event) {
        self.events.push(event);
    }

    /// Runs one frame and returns all of its output, with the pictures left out.
    pub fn output(&mut self, mut ui_fn: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events: std::mem::take(&mut self.events),
            ..egui::RawInput::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| ui_fn(ui));
        out.textures_delta.clear();
        out
    }

    /// Runs one frame and returns its shapes.
    pub fn shapes(&mut self, ui_fn: impl FnMut(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
        self.output(ui_fn).shapes
    }

    /// A pinch or Ctrl+wheel zoom by `factor` at the pointer.
    pub fn zoom(&mut self, factor: f32) {
        self.events.push(egui::Event::Zoom(factor));
    }

    /// Runs one frame without tessellating it; returns the number of shapes.
    pub fn frame_only(&mut self, mut ui_fn: impl FnMut(&mut egui::Ui)) -> usize {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events: std::mem::take(&mut self.events),
            ..egui::RawInput::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| ui_fn(ui));
        out.textures_delta.clear();
        out.shapes.len()
    }

    /// Runs one frame and returns the tessellated output.
    pub fn frame(&mut self, mut ui_fn: impl FnMut(&mut egui::Ui)) -> Vec<egui::ClippedPrimitive> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events: std::mem::take(&mut self.events),
            ..egui::RawInput::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| ui_fn(ui));
        out.textures_delta.clear();
        self.ctx.tessellate(out.shapes, out.pixels_per_point)
    }
}

/// A stable digest (FNV-1a) of tessellated output: identical digests draw identical pixels.
pub fn digest(prims: &[egui::ClippedPrimitive]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    for cp in prims {
        for v in [
            cp.clip_rect.min.x,
            cp.clip_rect.min.y,
            cp.clip_rect.max.x,
            cp.clip_rect.max.y,
        ] {
            eat(&v.to_bits().to_le_bytes());
        }
        match &cp.primitive {
            egui::epaint::Primitive::Mesh(m) => {
                eat(format!("{:?}", m.texture_id).as_bytes());
                for i in &m.indices {
                    eat(&i.to_le_bytes());
                }
                for v in &m.vertices {
                    for f in [v.pos.x, v.pos.y, v.uv.x, v.uv.y] {
                        eat(&f.to_bits().to_le_bytes());
                    }
                    eat(&v.color.to_array());
                }
            }
            egui::epaint::Primitive::Callback(_) => eat(b"callback"),
            egui::epaint::Primitive::Clear(r) => eat(format!("clear{r:?}").as_bytes()),
        }
    }
    h
}

pub fn arc(d: Drawing) -> Arc<Drawing> {
    Arc::new(d)
}

/// A word of the library in brackets, as a host in another language has its own.
pub fn bracketed(word: impl std::fmt::Display) -> std::borrow::Cow<'static, str> {
    format!("<{word}>").into()
}

/// All texts of a picture.
pub fn written(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    fn read(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(all) => all.iter().for_each(|s| read(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for shape in shapes {
        read(&shape.shape, &mut out);
    }
    out
}

/// The words that stand outside of all brackets and are none of the host's.
pub fn untranslated(texts: &[String], of_host: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for text in texts {
        let mut depth = 0;
        let bare = |c: char| {
            match c {
                '<' => depth += 1,
                '>' => depth -= 1,
                c if depth == 0 && c.is_alphabetic() => return c,
                _ => {}
            }
            ' '
        };
        let bare: String = text.chars().map(bare).collect();
        let words = bare.split_whitespace().filter(|w| !of_host.contains(w));
        out.extend(words.map(|w| format!("{w} in {text:?}")));
    }
    out
}
