//! A stack-up seen from the side: the layers, the makes of vias through them, and a table of their figures.
//!
//! The drawing is a diagram. Its units are those of the text in it, not millimetres of the board: see
//! [`StackOptions::true_scale`].

use std::fmt::Write as _;

use ecad_model::board::HoleFill;
use ecad_model::geometry::{Coord, HAlign, TextMetrics, VAlign};
use ecad_model::layer::{Layer, StackEntry, StackMaterial};
use ecad_model::stackup::{
    DielectricKind, DielectricModel, EdgeConnector, KnownMaterial, Stackup, SurfaceFinish, ViaKind,
    ViaType,
};

use crate::board::hole_color;
use crate::{
    Anchor, Bounds, DrawLayer, Drawing, Item, LayerKind, Owner, Prim, Pt, Rgba, SelectionTargets,
    TextFont,
};

/// Key of the drawing layer with the layers of the board.
pub const LAYERS_KEY: &str = "stack_layers";
/// Key of the drawing layer with the vias.
pub const VIAS_KEY: &str = "stack_vias";
/// Key of the drawing layer with the names, the table and the notes.
pub const TEXT_KEY: &str = "stack_text";

/// How [`side_view`] draws.
#[derive(Debug, Clone, PartialEq)]
pub struct StackOptions {
    /// Light ink on a dark ground.
    pub dark: bool,
    /// Draws the layers as thick as they are in relation to each other. Otherwise a thick layer is higher than a thin
    /// one, but each is high enough to be told apart.
    pub true_scale: bool,
    /// Writes the table of figures beside the layers.
    pub table: bool,
    /// Fills gaps in the table with published figures of the material, in italics.
    pub typical: bool,
    /// Gives thicknesses in mil.
    pub mils: bool,
    /// The most makes of vias to draw. A note counts the rest.
    pub max_vias: usize,
    /// Materials with figures that go before the published ones, by the name that a layer gives.
    pub materials: Vec<KnownMaterial>,
}

impl Default for StackOptions {
    fn default() -> Self {
        Self {
            dark: false,
            true_scale: false,
            table: true,
            typical: true,
            mils: false,
            max_vias: 8,
            materials: Vec::new(),
        }
    }
}

/// Cap height of the text.
const CAP: f32 = 1.5;
/// Distance between two lines of text.
const LINE: f32 = 2.8;
/// Height of the whole stack at true scale.
const TRUE_HEIGHT: f32 = 48.0;
/// Width of the pad at the left that shows the bare finish.
const PAD: f32 = 7.0;
/// Space around things.
const GAP: f32 = 3.0;

struct Inks {
    ground: Rgba,
    text: Rgba,
    faint: Rgba,
    copper: Rgba,
    copper_edge: Rgba,
}

impl Inks {
    fn of(dark: bool) -> Self {
        let copper = Rgba::hex(0xc9_7b3c);
        let copper_edge = Rgba::hex(0x8a_4f20);
        if dark {
            Self {
                ground: Rgba::hex(0x1c_1f24),
                text: Rgba::hex(0xe6_e8eb),
                faint: Rgba::hex(0x9a_a1ab),
                copper,
                copper_edge,
            }
        } else {
            Self {
                ground: Rgba::hex(0xff_ffff),
                text: Rgba::hex(0x1f_2328),
                faint: Rgba::hex(0x66_6d76),
                copper,
                copper_edge,
            }
        }
    }
}

fn rect(x: [f32; 2], y: [f32; 2]) -> Prim {
    let ring = vec![[x[0], y[0]], [x[1], y[0]], [x[1], y[1]], [x[0], y[1]]];
    Prim::Fill { rings: vec![ring] }
}

fn line(a: Pt, b: Pt, width: f32) -> Prim {
    Prim::Stroke {
        points: vec![a, b],
        width,
        closed: false,
    }
}

/// One line of text. A line break in it becomes a space, since what is written here has a row of its own.
fn text(text: &str, position: Pt, h: HAlign) -> Prim {
    Prim::Text {
        text: text.lines().collect::<Vec<_>>().join(" "),
        position,
        height: CAP,
        rotation: 0.0,
        anchor: Anchor {
            h,
            v: VAlign::Middle,
        },
        mirrored: false,
        bold: false,
        italic: false,
        font: TextFont::Sans,
        metrics: TextMetrics::KiCad,
        width: 0.0,
        thickness: 0.0,
        fit: 0.0,
        net_bars: false,
        line_spacing: 1.0,
        kicad_em: false,
    }
}

fn restyled(mut prim: Prim, make_bold: bool, make_italic: bool) -> Prim {
    if let Prim::Text { bold, italic, .. } = &mut prim {
        *bold = make_bold;
        *italic = make_italic;
    }
    prim
}

/// How wide `s` is as drawn, with the ink that bold letters have beyond their advance.
fn width_of(s: &str, bold: bool) -> f32 {
    const BOLD: f32 = 1.06;
    let prim = text(s, [0.0; 2], HAlign::Left);
    let Prim::Text { text: line, .. } = &prim else {
        return 0.0;
    };
    let width = crate::line_width(&prim, line).unwrap_or(0.0);
    if bold { width * BOLD } else { width }
}

/// A number without needless zeros.
fn number(v: f64) -> String {
    if v != 0.0 && !(1e-3..1e6).contains(&v.abs()) {
        return format!("{v:.2e}");
    }
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A thickness or a diameter with its unit.
fn length(v: Coord, mils: bool) -> String {
    let nm = v as f64;
    if mils {
        format!("{} mil", number((nm / 25_400.0 * 100.0).round() / 100.0))
    } else if v.abs() < 1_000_000 {
        format!("{} µm", number((nm / 100.0).round() / 10.0))
    } else {
        format!("{} mm", number(nm / 1e6))
    }
}

/// What a layer is, in words.
fn material_name(e: &StackEntry) -> &'static str {
    match e.material {
        StackMaterial::Copper => "Copper",
        StackMaterial::Dielectric => match e.kind {
            Some(DielectricKind::Core) => "Core",
            Some(DielectricKind::Prepreg) => "Prepreg",
            None => "Dielectric",
        },
        StackMaterial::SolderMask => "Solder mask",
        StackMaterial::Silkscreen => "Silkscreen",
        StackMaterial::SolderPaste => "Solder paste",
        StackMaterial::Coverlay => "Coverlay",
        StackMaterial::Adhesive => "Adhesive",
        StackMaterial::Stiffener => "Stiffener",
    }
}

fn entry_color(e: &StackEntry, inks: &Inks) -> Rgba {
    if let (Some(c), false) = (e.color, e.material == StackMaterial::Copper) {
        // Sources give masks some transparency, which has nothing to shine through to here.
        return Rgba([c.r, c.g, c.b, 255]);
    }
    match e.material {
        StackMaterial::Copper => inks.copper,
        StackMaterial::Dielectric => match e.kind {
            Some(DielectricKind::Prepreg) => Rgba::hex(0xd9_cf8f),
            Some(DielectricKind::Core) => Rgba::hex(0xb9_ab62),
            None => Rgba::hex(0xc9_bd79),
        },
        StackMaterial::SolderMask => Rgba::hex(0x1f_7a45),
        StackMaterial::Silkscreen => Rgba::hex(0xd8_dade),
        StackMaterial::SolderPaste => Rgba::hex(0x9b_9fa6),
        StackMaterial::Coverlay => Rgba::hex(0xc2_7f1e),
        StackMaterial::Adhesive => Rgba::hex(0xe3_c9a0),
        StackMaterial::Stiffener => Rgba::hex(0x8d_939c),
    }
}

/// Diagonal lines over the rectangle: how a drawing marks a cured core.
fn hatch(x: [f32; 2], y: [f32; 2]) -> Vec<Prim> {
    const PITCH: f32 = 2.4;
    let height = y[1] - y[0];
    let mut out = Vec::new();
    let mut start = x[0] - height;
    while start < x[1] {
        // The line goes up to the right from `(start, y[0])`, cut at the sides.
        let from = start.max(x[0]);
        let to = (start + height).min(x[1]);
        if to - from > 0.05 {
            out.push(line(
                [from, y[0] + from - start],
                [to, y[0] + to - start],
                0.1,
            ));
        }
        start += PITCH;
    }
    out
}

/// Dashes in the middle of the rectangle: the glass cloth of a prepreg.
fn weave(x: [f32; 2], y: [f32; 2]) -> Vec<Prim> {
    let middle = f32::midpoint(y[0], y[1]);
    let mut out = Vec::new();
    let mut at = x[0] + 0.6;
    while at + 1.2 < x[1] {
        out.push(line([at, middle], [at + 1.2, middle], 0.12));
        at += 2.4;
    }
    out
}

/// Where the rows are, from top to bottom.
struct Rows {
    /// Lower and upper edge of each layer.
    y: Vec<[f32; 2]>,
    /// The copper layers, by index.
    copper: Vec<usize>,
}

impl Rows {
    fn of(stack: &Stackup, true_scale: bool) -> Self {
        let total = stack.thickness().max(1) as f32;
        let mut top = 0.0;
        let y = stack.layers.iter().map(|l| {
            let t = l.entry.thickness.max(0) as f32;
            let height = if true_scale {
                (t / total * TRUE_HEIGHT).max(0.15)
            } else {
                // The root brings a 1.5 mm core and a 35 µm foil onto one page.
                2.2 + 4.5 * (t / 1e6).min(4.0).sqrt()
            };
            let row = [top - height, top];
            top -= height;
            row
        });
        Self {
            y: y.collect(),
            copper: stack.copper(),
        }
    }

    fn bottom(&self) -> f32 {
        self.y.last().map_or(0.0, |y| y[0])
    }

    /// The index of the row of a copper layer.
    fn copper_row(&self, stack: &Stackup, layer: Layer) -> Option<usize> {
        let mut copper = self.copper.iter().copied();
        copper.find(|&i| stack.layers[i].entry.layer == Some(layer))
    }
}

/// Middles of lines of text next to `wanted`, from top to bottom, that keep `pitch` between each other and move as
/// little as that takes.
fn spread(wanted: &[f32], pitch: f32) -> Vec<f32> {
    // Neighbours that would touch are gathered into blocks: the mean place of the first line and the count.
    let mut blocks: Vec<(f32, usize)> = Vec::new();
    for &w in wanted {
        blocks.push((w, 1));
        while let [.., a, b] = blocks[..]
            && a.0 - a.1 as f32 * pitch < b.0
        {
            let (na, nb) = (a.1 as f32, b.1 as f32);
            // The first line of the lower block, counted back to the first of both.
            let first = (a.0 * na + (b.0 + na * pitch) * nb) / (na + nb);
            blocks.truncate(blocks.len() - 2);
            blocks.push((first, a.1 + b.1));
        }
    }
    let lines = blocks.into_iter();
    lines
        .flat_map(|(first, n)| (0..n).map(move |i| first - i as f32 * pitch))
        .collect()
}

/// One cell of the table.
#[derive(Clone, Default)]
struct Cell {
    text: String,
    typical: bool,
}

struct Column {
    title: String,
    right: bool,
    cells: Vec<Cell>,
}

fn figures(e: &StackEntry) -> Vec<(&'static str, f64, &'static str)> {
    let mut out = Vec::new();
    if e.material != StackMaterial::Copper {
        out.extend(e.dielectric_constant.map(|v| ("Dk", v, "")));
        out.extend(e.loss_tangent.map(|v| ("Df", v, "")));
    }
    out.extend(e.properties.figures());
    out
}

fn words(e: &StackEntry) -> Vec<(&'static str, String)> {
    let p = &e.properties;
    let model = p.dielectric_model.map(|m| match m {
        DielectricModel::Constant => "Constant".to_owned(),
        DielectricModel::DjordjevicSarkar => "Djordjevic-Sarkar".to_owned(),
    });
    let named = [
        ("Construction", p.construction.clone()),
        ("Process", p.process.clone()),
        ("Flammability", p.flammability.clone()),
        ("Dk model", model),
        ("Manufacturer", p.manufacturer.clone()),
        ("Description", p.description.clone()),
    ];
    let mut out: Vec<_> = named
        .into_iter()
        .filter_map(|(name, value)| Some((name, value.filter(|v| !v.is_empty())?)))
        .collect();
    if !p.other.is_empty() {
        let pairs: Vec<String> = p.other.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        out.push(("Other", pairs.join("; ")));
    }
    out
}

/// The order of the figures in the table.
const FIGURES: [&str; 16] = [
    "Dk",
    "Df",
    "Frequency",
    "Resistivity",
    "Dielectric strength",
    "Resin content",
    "Glass transition",
    "Decomposition",
    "Thermal conductivity",
    "Expansion in plane",
    "Expansion in Z",
    "Density",
    "Young's modulus",
    "Poisson's ratio",
    "Tensile strength",
    "Water absorption",
];

const WORDS: [&str; 7] = [
    "Construction",
    "Process",
    "Flammability",
    "Dk model",
    "Manufacturer",
    "Description",
    "Other",
];

/// The table: what is known of each layer, one column for each thing that at least one layer has.
fn table(stack: &Stackup, options: &StackOptions) -> Vec<Column> {
    let plain = |text: String| Cell {
        text,
        typical: false,
    };
    let entries: Vec<&StackEntry> = stack.layers.iter().map(|l| &l.entry).collect();
    let column = |title: &str, right, cell: &dyn Fn(&StackEntry) -> String| Column {
        title: title.to_owned(),
        right,
        cells: entries.iter().map(|e| plain(cell(e))).collect(),
    };
    let mut out = vec![
        column("Type", false, &|e| material_name(e).to_owned()),
        column("Material", false, &|e| e.substance.clone()),
        column("Thickness", true, &|e| {
            if e.thickness == 0 {
                return String::new();
            }
            let lock = if e.thickness_locked { " (locked)" } else { "" };
            format!("{}{lock}", length(e.thickness, options.mils))
        }),
        column("Weight", true, &|e| {
            e.copper_ounces()
                .map_or_else(String::new, |oz| format!("{oz:.1} oz"))
        }),
    ];
    let known: Vec<_> = entries
        .iter()
        .map(|e| {
            let material = e
                .material_among(&options.materials)
                .filter(|_| options.typical)?;
            Some(figures(&StackEntry {
                material: e.material,
                dielectric_constant: material.dielectric_constant,
                loss_tangent: material.loss_tangent,
                properties: material.properties,
                ..StackEntry::default()
            }))
        })
        .collect();
    for title in FIGURES {
        let mut unit = "";
        let cells = entries.iter().zip(&known).map(|(e, known)| {
            let own = figures(e).into_iter().find(|f| f.0 == title);
            let typical = own.is_none();
            let found = own.or_else(|| known.iter().flatten().find(|f| f.0 == title).copied());
            found.map_or_else(Cell::default, |(_, value, u)| {
                unit = u;
                Cell {
                    text: number(value),
                    typical,
                }
            })
        });
        let cells: Vec<Cell> = cells.collect();
        let title = if unit.is_empty() {
            title.to_owned()
        } else {
            format!("{title}\n{unit}")
        };
        out.push(Column {
            title,
            right: true,
            cells,
        });
    }
    for title in WORDS {
        out.push(column(title, false, &|e| {
            let found = words(e).into_iter().find(|w| w.0 == title);
            found.map_or_else(String::new, |w| w.1)
        }));
    }
    out.retain(|c| c.cells.iter().any(|cell| !cell.text.is_empty()));
    out
}

/// The builder of the picture.
struct View<'a> {
    stack: &'a Stackup,
    rows: Rows,
    inks: Inks,
    mils: bool,
    layers: Vec<Item>,
    vias: Vec<Item>,
    text: Vec<Item>,
}

/// Half the width of the hole of a via and of its land.
fn via_size(via: &ViaType) -> (f32, f32) {
    let drill = via.drill.max(0) as f32 / 1e6;
    let hole = 0.9 + 2.2 * drill.min(1.2);
    let ratio = if via.drill > 0 && via.diameter > via.drill {
        via.diameter as f32 / via.drill as f32
    } else {
        2.0
    };
    (hole, hole * ratio.clamp(1.4, 2.4))
}

/// What is written below a via.
fn via_notes(stack: &Stackup, via: &ViaType, mils: bool) -> Vec<String> {
    let place = |layer: Layer| {
        let copper = stack.copper();
        let mut found = copper.iter();
        let at = found.position(|&i| stack.layers[i].entry.layer == Some(layer));
        at.map_or_else(|| "?".to_owned(), |n| (n + 1).to_string())
    };
    let mut out = vec![
        via.kind.name().to_owned(),
        format!("L{} to L{}", place(via.span.from), place(via.span.to)),
    ];
    if via.drill > 0 {
        out.push(format!("Hole {}", length(via.drill, mils)));
    }
    if via.diameter > 0 {
        out.push(format!("Pad {}", length(via.diameter, mils)));
    }
    let p = &via.protection;
    let mut closed = Vec::new();
    if p.filled {
        closed.push("filled");
    }
    if p.capped {
        closed.push("capped");
    }
    if p.plugged != [false; 2] {
        closed.push("plugged");
    }
    if p.covered != [false; 2] {
        closed.push("covered");
    }
    // The mask reaches only the ends on the outside.
    let open =
        [Layer::TOP_COPPER, Layer::BOTTOM_COPPER].map(|l| l == via.span.from || l == via.span.to);
    let sides = [0, 1].map(|side| open[side].then_some(via.tented[side]));
    if via.count > 0 {
        closed.extend(match sides {
            [None, None] => None,
            [Some(true) | None, Some(true) | None] => Some("tented"),
            [Some(true), Some(false)] => Some("tented on top"),
            [Some(false), Some(true)] => Some("tented below"),
            [Some(false) | None, Some(false) | None] => Some("open mask"),
        });
    }
    // Two words fit below one via.
    for pair in closed.chunks(2) {
        out.push(pair.join(", "));
    }
    out.push(match via.count {
        0 => "allowed, not used".to_owned(),
        n => format!("{n} on the board"),
    });
    out
}

impl View<'_> {
    fn layer(&mut self, index: usize, prim: Prim, color: Rgba) {
        let owner = Some(Owner::StackLayer(index));
        self.layers
            .push(Item::new(prim).owner(owner).color(Some(color)));
    }

    /// The bands of the layers between `x[0]` and `x[1]`.
    fn bands(&mut self, x: [f32; 2]) {
        for i in 0..self.stack.layers.len() {
            let e = &self.stack.layers[i].entry;
            let y = self.rows.y[i];
            let color = entry_color(e, &self.inks);
            let kind = e.kind.filter(|_| e.material == StackMaterial::Dielectric);
            let printed = matches!(
                e.material,
                StackMaterial::Silkscreen | StackMaterial::SolderPaste
            );
            if printed {
                self.printed(i, x, color);
                continue;
            }
            self.layer(i, rect(x, y), color);
            let marks = match kind {
                Some(DielectricKind::Core) => hatch(x, y),
                Some(DielectricKind::Prepreg) => weave(x, y),
                None => Vec::new(),
            };
            let mark = Rgba::hex(0x6b_5f2c).with_alpha(150);
            for prim in marks {
                self.layer(i, prim, mark);
            }
        }
    }

    /// Ink covers only parts of the board, and paste only pads.
    fn printed(&mut self, i: usize, x: [f32; 2], color: Rgba) {
        let y = self.rows.y[i];
        if self.stack.layers[i].entry.material == StackMaterial::SolderPaste {
            self.layer(i, rect([x[0] + 1.0, x[0] + PAD - 1.0], y), color);
            return;
        }
        let above = self.rows.copper.first().is_some_and(|&c| i < c);
        // The ink is as thick as the row at true scale and flat on the board otherwise.
        let ink = (y[1] - y[0]).min(0.9);
        let y = if above {
            [y[0], y[0] + ink]
        } else {
            [y[1] - ink, y[1]]
        };
        let mut at = x[0] + PAD + 2.0;
        while at + 3.0 < x[1] {
            self.layer(i, rect([at, at + 3.0], y), color);
            at += 9.0;
        }
    }

    /// Cuts the coatings over the copper of one side away between `x[0]` and `x[1]`, and lays the finish on the bare
    /// copper.
    fn bare(&mut self, x: [f32; 2], side: usize, vias: bool) {
        let (Some(&first), Some(&last)) = (self.rows.copper.first(), self.rows.copper.last())
        else {
            return;
        };
        let (coats, face) = if side == 0 {
            (0..first, self.rows.y[first][1])
        } else {
            (last + 1..self.stack.layers.len(), self.rows.y[last][0])
        };
        let mut cut = Vec::new();
        for i in coats.filter(|&i| {
            let m = self.stack.layers[i].entry.material;
            matches!(
                m,
                StackMaterial::SolderMask | StackMaterial::Coverlay | StackMaterial::Silkscreen
            )
        }) {
            cut.push(self.rows.y[i]);
        }
        let ground = self.inks.ground;
        let items = if vias {
            &mut self.vias
        } else {
            &mut self.layers
        };
        let mut paint = |prim, color| items.push(Item::new(prim).color(Some(color)));
        for y in cut {
            paint(rect(x, y), ground);
        }
        if let Some(finish) = &self.stack.finish[side] {
            let y = if side == 0 {
                [face, face + 0.5]
            } else {
                [face - 0.5, face]
            };
            paint(rect(x, y), finish_color(finish));
        }
    }

    /// One make of vias, with its middle at `x`.
    fn via(&mut self, via: &ViaType, x: f32) {
        let ends = [via.span.from, via.span.to].map(|l| self.rows.copper_row(self.stack, l));
        let [Some(a), Some(b)] = ends else { return };
        let (top, bottom) = (a.min(b), a.max(b));
        let owner = via.example.map(Owner::Via);
        let (hole, land) = via_size(via);
        let outer = [
            Some(top) == self.rows.copper.first().copied(),
            Some(bottom) == self.rows.copper.last().copied(),
        ];
        let mut y = [self.rows.y[bottom][0], self.rows.y[top][1]];
        let from_below = outer[1] && !outer[0];
        // A laser stops on the copper it is to reach.
        if via.kind == ViaKind::Micro && from_below {
            y[1] = self.rows.y[top][0];
        } else if via.kind == ViaKind::Micro {
            y[0] = self.rows.y[bottom][1];
        }
        let gap = |e: &StackEntry| entry_color(e, &self.inks);
        let filler = self.stack.layers[top..=bottom]
            .iter()
            .find(|l| l.entry.material == StackMaterial::Dielectric);
        let gap = filler.map_or(self.inks.ground, |l| gap(&l.entry));
        let mut items = Vec::new();
        let mut paint = |prim, color| {
            items.push(Item::new(prim).owner(owner).color(Some(color)));
        };
        // Copper that belongs to another net keeps clear of the barrel.
        for &i in &self.rows.copper {
            if (top..=bottom).contains(&i) {
                let y = self.rows.y[i];
                for side in [-1.0, 1.0] {
                    let from = x + side * land;
                    let to = from + side * 0.8;
                    paint(rect([from.min(to), from.max(to)], y), gap);
                }
            }
        }
        // A laser leaves a hole that narrows towards its end.
        let narrow = if via.kind == ViaKind::Micro { 0.6 } else { 1.0 };
        let (low, high) = if from_below {
            (hole, hole * narrow)
        } else {
            (hole * narrow, hole)
        };
        let wall = 0.45;
        let trapezoid = |low: f32, high: f32, y: [f32; 2]| Prim::Fill {
            rings: vec![vec![
                [x - low, y[0]],
                [x + low, y[0]],
                [x + high, y[1]],
                [x - high, y[1]],
            ]],
        };
        paint(trapezoid(low + wall, high + wall, y), self.inks.copper);
        for side in [-1.0, 1.0] {
            paint(
                line(
                    [x + side * (low + wall), y[0]],
                    [x + side * (high + wall), y[1]],
                    0.1,
                ),
                self.inks.copper_edge,
            );
        }
        let p = &via.protection;
        let conductive = self.stack.plating.fill == Some(HoleFill::Conductive);
        let inside = if p.filled && conductive {
            Rgba::hex(0xb0_6a35)
        } else if p.filled {
            // A cap has a colour of its own, and here the fill below it shows.
            let filled = ecad_model::board::ViaProtection {
                capped: false,
                ..*p
            };
            hole_color(&filled).unwrap_or(self.inks.ground)
        } else {
            self.inks.ground
        };
        paint(trapezoid(low, high, y), inside);
        let height = y[1] - y[0];
        let plug = Rgba::hex(0x6f_6b63);
        if p.plugged[0] {
            paint(trapezoid(high, high, [y[1] - height * 0.25, y[1]]), plug);
        }
        if p.plugged[1] {
            paint(trapezoid(low, low, [y[0], y[0] + height * 0.25]), plug);
        }
        if p.capped {
            for (y, half) in [([y[1] - 0.7, y[1]], high), ([y[0], y[0] + 0.7], low)] {
                paint(rect([x - half, x + half], y), self.inks.copper);
                paint(
                    line([x - half, y[0]], [x + half, y[0]], 0.08),
                    self.inks.copper_edge,
                );
            }
        }
        self.vias.append(&mut items);
        for side in 0..2 {
            if outer[side] && !via.tented[side] && via.count > 0 {
                self.bare([x - land, x + land], side, true);
                // The finish lies on the ring and not over an open hole.
                let half = if side == 0 { high } else { low };
                if !p.capped {
                    let at = if side == 0 {
                        [y[1], y[1] + 0.5]
                    } else {
                        [y[0] - 0.5, y[0]]
                    };
                    let color = if p.filled || p.plugged[side] {
                        inside
                    } else {
                        self.inks.ground
                    };
                    let item = Item::new(rect([x - half, x + half], at)).color(Some(color));
                    self.vias.push(item);
                }
            }
        }
        let notes = via_notes(self.stack, via, self.mils);
        for (n, note) in notes.into_iter().enumerate() {
            let y = self.rows.bottom() - GAP - n as f32 * LINE;
            let ink = if n == 0 {
                self.inks.text
            } else {
                self.inks.faint
            };
            let prim = restyled(text(&note, [x, y], HAlign::Center), n == 0, false);
            self.text
                .push(Item::new(prim).owner(owner).color(Some(ink)));
        }
    }

    fn write(&mut self, prim: Prim, ink: Rgba, owner: Option<Owner>) {
        self.text
            .push(Item::new(prim).owner(owner).color(Some(ink)));
    }
}

fn finish_color(finish: &SurfaceFinish) -> Rgba {
    if let Some(c) = finish.color {
        return Rgba([c.r, c.g, c.b, 255]);
    }
    let name = finish.name.to_ascii_lowercase();
    Rgba::hex(
        if name.contains("gold") || name.contains("enig") || name.contains("enepig") {
            0xe8_c33a
        } else if name.contains("osp") {
            0xd9_9a6c
        } else {
            0xc4_c9cf
        },
    )
}

/// What holds for the whole board, a line for each.
fn summary(stack: &Stackup, mils: bool) -> Vec<String> {
    let copper = stack.copper().len();
    let mut first = format!(
        "{} thick, {copper} copper layer{}",
        length(stack.thickness(), mils),
        if copper == 1 { "" } else { "s" }
    );
    if stack.assumed {
        first.push_str(". The file has no stack-up: this is a usual one");
    }
    let mut out = vec![first];
    let finish = |f: &SurfaceFinish| {
        let mut s = if f.name.is_empty() {
            "unnamed".to_owned()
        } else {
            f.name.clone()
        };
        if !f.material.is_empty() {
            let _ = write!(s, " ({})", f.material);
        }
        if let Some(t) = f.thickness {
            let _ = write!(s, ", {}", length(t, mils));
        }
        s
    };
    match &stack.finish {
        [Some(a), Some(b)] if a == b => out.push(format!("Finish: {}", finish(a))),
        sides => {
            for (side, f) in ["Top", "Bottom"].into_iter().zip(sides) {
                if let Some(f) = f {
                    out.push(format!("{side} finish: {}", finish(f)));
                }
            }
        }
    }
    let p = &stack.plating;
    let mut plating = Vec::new();
    for (what, t) in [("walls", p.hole_wall), ("caps", p.cap), ("edges", p.edge)] {
        if let Some(t) = t {
            plating.push(format!("{what} {}", length(t, mils)));
        }
    }
    if !plating.is_empty() {
        out.push(format!("Copper plating: {}", plating.join(", ")));
    }
    match p.fill {
        Some(HoleFill::Insulating) => out.push("Filled holes: resin".to_owned()),
        Some(HoleFill::Conductive) => out.push("Filled holes: conductive".to_owned()),
        None => {}
    }
    let mut build = Vec::new();
    if stack.build.impedance_controlled {
        build.push("controlled impedance");
    }
    match stack.build.edge_connector {
        EdgeConnector::None => {}
        EdgeConnector::Plain => build.push("edge connector"),
        EdgeConnector::Bevelled => build.push("bevelled edge connector"),
    }
    if stack.build.edge_plating {
        build.push("plated edge");
    }
    if !build.is_empty() {
        out.push(format!("Build: {}", build.join(", ")));
    }
    out
}

/// Draws `stack` from the side with the makes of `vias` ([`ecad_model::Board::via_types`]). The layers are owned by
/// [`Owner::StackLayer`] with their index in [`Stackup::layers`], and a make of vias by [`Owner::Via`] with one of them.
pub fn side_view(stack: &Stackup, vias: &[ViaType], options: &StackOptions) -> Drawing {
    let mut view = View {
        stack,
        rows: Rows::of(stack, options.true_scale),
        inks: Inks::of(options.dark),
        mils: options.mils,
        layers: Vec::new(),
        vias: Vec::new(),
        text: Vec::new(),
    };
    let drawn = |via: &&ViaType| {
        let on = |l| view.rows.copper_row(stack, l).is_some();
        on(via.span.from) && on(via.span.to)
    };
    let fitting: Vec<&ViaType> = vias.iter().filter(drawn).collect();
    let shown = &fitting[..fitting.len().min(options.max_vias)];

    // The body: a bare pad at the left, and then the vias, each as wide as its notes.
    let mut middles = Vec::new();
    let mut x = PAD + GAP;
    for via in shown {
        let notes = via_notes(stack, via, options.mils);
        let widest = notes.iter().map(|n| width_of(n, true)).fold(0.0, f32::max);
        let half = (widest / 2.0).max(via_size(via).1 + 1.0) + GAP / 2.0;
        middles.push(x + half);
        x += 2.0 * half;
    }
    let body = [0.0, x.max(36.0)];
    view.bands(body);
    for side in 0..2 {
        view.bare([1.0, PAD - 1.0], side, false);
    }
    let copper_span = [view.rows.copper.first(), view.rows.copper.last()];
    if let ([Some(&a), Some(&b)], true) = (copper_span, stack.build.edge_plating) {
        let y = [view.rows.y[b][0], view.rows.y[a][1]];
        let prim = rect([-0.8, 0.0], y);
        let ink = view.inks.copper;
        view.layers.push(Item::new(prim).color(Some(ink)));
    }
    for (via, middle) in shown.iter().zip(&middles) {
        view.via(via, *middle);
    }

    let wanted: Vec<f32> = view
        .rows
        .y
        .iter()
        .map(|y| f32::midpoint(y[0], y[1]))
        .collect();
    let lines = spread(&wanted, LINE);
    let (text_ink, faint) = (view.inks.text, view.inks.faint);

    // Names at the left.
    let mut copper = 0;
    for (i, l) in stack.layers.iter().enumerate() {
        let mut name = l.entry.name.clone();
        if l.entry.material == StackMaterial::Copper {
            copper += 1;
            name = format!("{name}  L{copper}");
        }
        let owner = Some(Owner::StackLayer(i));
        let to = [body[0] - 1.0, wanted[i]];
        let from = [body[0] - 4.0, lines[i]];
        view.write(line(from, to, 0.08), faint, None);
        let at = [body[0] - 5.0, lines[i]];
        view.write(text(&name, at, HAlign::Right), text_ink, owner);
    }

    // Figures at the right.
    let mut any_typical = false;
    let mut x = body[1] + 5.0;
    let columns = if options.table {
        table(stack, options)
    } else {
        Vec::new()
    };
    if !columns.is_empty() {
        for (&w, &l) in wanted.iter().zip(&lines) {
            let ends = [[body[1] + 1.0, w], [body[1] + 4.0, l]];
            view.write(line(ends[0], ends[1], 0.08), faint, None);
        }
    }
    let head = lines.first().map_or(0.0, |y| y.max(0.0)) + LINE * 1.3;
    for column in columns {
        let title: Vec<&str> = column.title.lines().collect();
        let texts = column.cells.iter().map(|c| width_of(&c.text, false));
        let widest = texts.chain(title.iter().map(|t| width_of(t, true)));
        let width = widest.fold(0.0, f32::max);
        let (at, h) = if column.right {
            (x + width, HAlign::Right)
        } else {
            (x, HAlign::Left)
        };
        for (n, part) in title.iter().rev().enumerate() {
            let y = head + n as f32 * LINE;
            let bold = title.len() == 1 || n == 1;
            view.write(restyled(text(part, [at, y], h), bold, false), faint, None);
        }
        for (i, cell) in column.cells.into_iter().enumerate() {
            if cell.text.is_empty() {
                continue;
            }
            any_typical |= cell.typical;
            let ink = if cell.typical { faint } else { text_ink };
            let prim = restyled(text(&cell.text, [at, lines[i]], h), false, cell.typical);
            view.write(prim, ink, Some(Owner::StackLayer(i)));
        }
        x += width + GAP;
    }

    // Notes below the table, or below the vias without one.
    let mut notes = summary(stack, options.mils);
    let hidden = vias.len() - shown.len();
    if hidden > 0 {
        let more = if hidden == 1 {
            "1 more make of vias is not drawn".to_owned()
        } else {
            format!("{hidden} more makes of vias are not drawn")
        };
        notes.push(more);
    }
    if any_typical {
        notes.push("Italic: typical figures of the material, not from the design".to_owned());
    }
    if options.true_scale {
        notes.push("Layers are to scale, vias and widths are not".to_owned());
    } else {
        notes.push("Not to scale".to_owned());
    }
    let floor = lines.last().map_or(0.0, |y| y.min(view.rows.bottom())) - GAP;
    let (at, start) = if options.table {
        (body[1] + 5.0, floor)
    } else {
        let longest = shown
            .iter()
            .map(|v| via_notes(stack, v, options.mils).len());
        (0.0, floor - longest.max().unwrap_or(0) as f32 * LINE)
    };
    for (n, note) in notes.into_iter().enumerate() {
        let y = start - n as f32 * LINE;
        let ink = if n == 0 { text_ink } else { faint };
        view.write(text(&note, [at, y], HAlign::Left), ink, None);
    }

    let layer = |key: &str, name: &str, kind, color, items| DrawLayer {
        items,
        ..DrawLayer::new(key, name, kind, color, true)
    };
    let layers = vec![
        layer(
            LAYERS_KEY,
            "Layers",
            LayerKind::Other,
            view.inks.copper,
            view.layers,
        ),
        layer(
            VIAS_KEY,
            "Vias",
            LayerKind::Drill,
            view.inks.copper,
            view.vias,
        ),
        layer(TEXT_KEY, "Text", LayerKind::Other, text_ink, view.text),
    ];
    let mut frame = Bounds::EMPTY;
    for l in &layers {
        frame.union(&l.bounds());
    }
    Drawing {
        targets: SelectionTargets::default(),
        layers,
        frame: frame.expand(GAP),
        background: view.inks.ground,
        substrate: None,
        substrate_regions: Vec::new(),
        mirrored: false,
        images: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::spread;

    #[test]
    fn lines_keep_their_distance_and_stay_close() {
        let far = spread(&[10.0, 0.0, -10.0], 2.0);
        assert_eq!(far, [10.0, 0.0, -10.0]);
        let close = spread(&[1.0, 0.5, 0.0, -20.0], 2.0);
        assert_eq!(close, [2.5, 0.5, -1.5, -20.0]);
    }
}
