//! A stack-up in words: a table of its layers, and lines for the board and its vias.

use std::fmt::Write as _;

#[cfg(feature = "serde")]
use serde::Serialize;

use super::{EdgeConnector, KnownMaterial, Stackup, SurfaceFinish, ViaType};
use crate::board::HoleFill;
use crate::geometry::Coord;
use crate::layer::{Layer, StackEntry, StackMaterial};

/// What [`table`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TableOptions<'a> {
    /// Gives thicknesses in mil.
    pub mils: bool,
    /// Fills gaps with figures of the material that are not from the design.
    pub typical: bool,
    /// Materials with figures that go before the published ones, by the name that a layer gives.
    pub materials: &'a [KnownMaterial],
}

/// One cell of a [`StackColumn`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct StackCell {
    /// What it says; empty when nothing is known.
    pub text: String,
    /// It is a figure of the material and not from the design.
    pub typical: bool,
}

/// One column of the [`table`] of a stack-up.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct StackColumn {
    /// What it is about, such as `Glass transition`.
    pub title: &'static str,
    /// The unit of all its cells. Empty for words, and for lengths and weights, which have a unit each.
    pub unit: &'static str,
    /// It holds numbers, which stand at the right.
    pub right: bool,
    /// A cell for each layer, from top to bottom.
    pub cells: Vec<StackCell>,
}

/// A number without needless zeros.
fn number(v: f64) -> String {
    if v != 0.0 && !(1e-3..1e6).contains(&v.abs()) {
        return format!("{v:.2e}");
    }
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// A thickness or a diameter with its unit: in mil, or else in µm below 1 mm and in mm from there.
pub fn length_text(v: Coord, mils: bool) -> String {
    let nm = v as f64;
    if mils {
        format!("{} mil", number((nm / 25_400.0 * 1e3).round() / 1e3))
    } else if v.unsigned_abs() < 1_000_000 {
        format!("{} µm", number((nm / 100.0).round() / 10.0))
    } else {
        format!("{} mm", number(nm / 1e6))
    }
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
/// The names of the layers are in the stack-up.
pub fn table(stack: &Stackup, options: &TableOptions<'_>) -> Vec<StackColumn> {
    let plain = |text: String| StackCell {
        text,
        typical: false,
    };
    let entries: Vec<&StackEntry> = stack.layers.iter().map(|l| &l.entry).collect();
    let column = |title, right, cell: &dyn Fn(&StackEntry) -> String| StackColumn {
        title,
        unit: "",
        right,
        cells: entries.iter().map(|e| plain(cell(e))).collect(),
    };
    let mut out = vec![
        column("Type", false, &|e| e.kind_label().to_owned()),
        column("Material", false, &|e| e.substance.clone()),
        column("Thickness", true, &|e| {
            if e.thickness == 0 {
                return String::new();
            }
            let lock = if e.thickness_locked { " (locked)" } else { "" };
            format!("{}{lock}", length_text(e.thickness, options.mils))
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
                .material_among(options.materials)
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
            found.map_or_else(StackCell::default, |(_, value, u)| {
                unit = u;
                StackCell {
                    text: number(value),
                    typical,
                }
            })
        });
        let cells = cells.collect();
        out.push(StackColumn {
            title,
            unit,
            right: true,
            cells,
        });
    }
    for title in WORDS {
        out.push(column(title, false, &|e| {
            let found = e.properties.words().into_iter().find(|w| w.0 == title);
            found.map_or_else(String::new, |w| w.1)
        }));
    }
    out.retain(|c| c.cells.iter().any(|cell| !cell.text.is_empty()));
    out
}

/// The lines that say what a make of vias is: its kind, the copper layers it joins, hole, land, protection and count.
pub fn via_notes(stack: &Stackup, via: &ViaType, mils: bool) -> Vec<String> {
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
        out.push(format!("Hole {}", length_text(via.drill, mils)));
    }
    if via.diameter > 0 {
        out.push(format!("Pad {}", length_text(via.diameter, mils)));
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

/// What holds for the whole board, a line for each: the thickness, the finish, the plating and the build options.
pub fn summary(stack: &Stackup, mils: bool) -> Vec<String> {
    let copper = stack.copper().len();
    let mut first = format!(
        "{} thick, {copper} copper layer{}",
        length_text(stack.thickness(), mils),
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
            let _ = write!(s, ", {}", length_text(t, mils));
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
            plating.push(format!("{what} {}", length_text(t, mils)));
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
