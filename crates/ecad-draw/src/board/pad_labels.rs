//! The numbers and nets written on pads, placed once for every view.

use std::collections::HashMap;

use ecad_model::Board;
use ecad_model::board::{Pad, PadCopper, PadShape};
use ecad_model::geometry::{HAlign, Point, TextMetrics, VAlign};
use ecad_model::layer::{Layer, Side};

use super::{BoardOptions, pad_prims, side_copper};
use crate::{
    Anchor, Bounds, DrawLayer, Item, LayerKind, Prim, Pt, TextFont, dist_to_polyline, len,
    point_in_ring, pt,
};

/// Key of the layer that holds the labels.
pub const PAD_LABELS_KEY: &str = "pad_labels";

/// What [`board_drawing`](super::board_drawing) writes on the pads of the side it is seen from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PadLabels {
    /// Nothing.
    #[default]
    None,
    /// The pad number.
    Numbers,
    /// The pad number and under it the net, where both fit.
    NumbersAndNets,
}

/// Where a pad's number and net go: in the middle of its copper.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadLabel<'a> {
    /// Index in `Board::pads`.
    pub pad: usize,
    /// The middle of the copper, board millimetres.
    pub center: Pt,
    /// Width and height of the copper around `center`, whichever is less, millimetres.
    pub room: f32,
    /// Pad number, not empty.
    pub number: &'a str,
    /// Name of the pad's net.
    pub net: Option<&'a str>,
}

/// One line of a label, centred on the pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PadLabelLine<'a> {
    /// The text.
    pub text: &'a str,
    /// Font size (em) of a monospaced face, millimetres.
    pub size: f32,
    /// How far the middle of the line lies below the middle of the pad, millimetres.
    pub below: f32,
}

/// The labels of the pads with copper on `layer`. A pad inside a larger one of the same number
/// and part, such as a thermal via in an exposed pad, has none of its own.
pub fn pad_labels(board: &Board, layer: Layer) -> Vec<PadLabel<'_>> {
    let lands: Vec<(usize, &Pad, PadCopper)> = board
        .pads
        .iter()
        .enumerate()
        .filter(|(_, p)| !p.number.is_empty())
        .filter_map(|(i, p)| Some((i, p, p.copper_on(layer)?)))
        .collect();
    let mut alike: HashMap<(Option<usize>, &str), Vec<usize>> = HashMap::new();
    for (k, (_, p, _)) in lands.iter().enumerate() {
        alike.entry((p.component, &p.number)).or_default().push(k);
    }
    lands
        .iter()
        .enumerate()
        .filter(|(k, (_, p, c))| {
            let same = &alike[&(p.component, p.number.as_str())];
            !same.iter().any(|&o| {
                let (_, other, land) = &lands[o];
                o != *k && area(land) > area(c) && holds(other, land, pt(p.position))
            })
        })
        .filter_map(|(_, (i, p, c))| {
            let (center, room) = middle(p, c)?;
            Some(PadLabel {
                pad: *i,
                center,
                room,
                number: &p.number,
                net: p
                    .net
                    .and_then(|n| board.nets.get(n))
                    .map(|n| n.name.as_str()),
            })
        })
        .collect()
}

/// The labels as a layer over everything else, readable from the side in view.
pub(super) fn label_layer(board: &Board, options: &BoardOptions) -> Option<DrawLayer> {
    let (side, what) = (options.side, options.pad_labels);
    if what == PadLabels::None {
        return None;
    }
    let mut out = DrawLayer::new(
        PAD_LABELS_KEY,
        "Pad numbers",
        LayerKind::Other,
        options.colors.label,
        true,
    );
    for mut label in pad_labels(board, side_copper(side)) {
        if what == PadLabels::Numbers {
            label.net = None;
        }
        for line in label.lines(0.0, LARGEST) {
            // Capitals of a monospaced face are about seven tenths of its em.
            let height = 0.7 * line.size;
            let text = |thickness| Prim::Text {
                text: line.text.to_owned(),
                position: [label.center[0], label.center[1] - line.below],
                height,
                rotation: 0.0,
                anchor: Anchor {
                    h: HAlign::Center,
                    v: VAlign::Middle,
                },
                mirrored: side == Side::Bottom,
                bold: false,
                italic: false,
                font: TextFont::Stroke,
                metrics: TextMetrics::KiCad,
                width: 0.0,
                thickness,
                fit: 0.0,
                net_bars: false,
                line_spacing: 1.0,
                kicad_em: false,
            };
            // The rim keeps the text readable on copper and silkscreen of any colour.
            out.items
                .push(Item::new(text(height * 0.4)).color(Some(options.colors.label_rim)));
            out.items.push(Item::new(text(height / 7.0)));
        }
    }
    (!out.items.is_empty()).then_some(out)
}

/// Largest font size of the drawn labels, millimetres.
const LARGEST: f32 = 1.2;

/// Longest text that is measured at all, bytes.
const LONGEST: usize = 128;

impl<'a> PadLabel<'a> {
    /// The lines that fit on the pad with a font size of at least `smallest` and at most
    /// `largest` millimetres: the number, and the net under it when there is room for both. A
    /// view that zooms passes its limits in points divided by its scale.
    pub fn lines(&self, smallest: f32, largest: f32) -> Vec<PadLabelLine<'a>> {
        // A square of this side stays inside round and turned pads.
        let side = self.room * 0.7;
        let fit = |text: &str, height: f32| {
            if text.is_empty() || text.len() > LONGEST || text.contains(['\r', '\n']) {
                return None;
            }
            // The advance of a monospaced face, with some air at the ends.
            let size = (side / (0.66 * text.chars().count() as f32)).min(height);
            (size > 0.0 && size >= smallest).then_some(size.min(largest))
        };
        let Some(size) = fit(self.number, side * 0.85) else {
            return Vec::new();
        };
        let line = |text, size, below| PadLabelLine { text, size, below };
        match self.net.and_then(|n| Some((n, fit(n, side * 0.38)?))) {
            Some((net, net_size)) => {
                let size = size.min(side * 0.42);
                vec![
                    line(self.number, size, -0.58 * net_size),
                    line(net, net_size, 0.58 * size),
                ]
            }
            None => vec![line(self.number, size, 0.0)],
        }
    }
}

fn area(c: &PadCopper) -> f64 {
    c.size.width as f64 * c.size.height as f64
}

/// The filled shapes of a pad's copper.
fn shapes(pad: &Pad, copper: &PadCopper) -> Vec<Vec<Vec<Pt>>> {
    pad_prims(pad, copper, 0)
        .into_iter()
        .filter_map(|p| match p {
            Prim::Fill { rings } => Some(rings),
            _ => None,
        })
        .collect()
}

fn inside(rings: &[Vec<Pt>], p: Pt) -> bool {
    rings.iter().filter(|r| point_in_ring(r, p)).count() % 2 == 1
}

fn holds(pad: &Pad, copper: &PadCopper, p: Pt) -> bool {
    shapes(pad, copper).iter().any(|rings| inside(rings, p))
}

/// The middle of a pad's copper and the room around it.
fn middle(pad: &Pad, copper: &PadCopper) -> Option<(Pt, f32)> {
    if !matches!(
        copper.shape,
        PadShape::Custom { .. } | PadShape::Trapezoid { .. }
    ) {
        let turn = if pad.rotation.is_finite() {
            pad.rotation
        } else {
            0.0
        };
        let at = pad.position + copper.offset.rotated(Point::ZERO, turn);
        let room = len(copper.size.width.min(copper.size.height));
        return (room > 0.0).then_some((pt(at), room));
    }
    shapes(pad, copper)
        .iter()
        .filter_map(|rings| widest_spot(rings))
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// The point of a shape that is farthest from its edges, and twice that distance: the best
/// point of a grid, then moved by ever smaller steps.
fn widest_spot(rings: &[Vec<Pt>]) -> Option<(Pt, f32)> {
    const CELLS: u16 = 16;
    let mut b = Bounds::EMPTY;
    rings.iter().flatten().for_each(|p| b.include(*p));
    if b.is_empty() {
        return None;
    }
    let depth = |p: Pt| {
        let edge = rings
            .iter()
            .map(|r| dist_to_polyline(r, true, p))
            .fold(f32::INFINITY, f32::min);
        if inside(rings, p) { edge } else { -edge }
    };
    let mut step = b.size().map(|s| s / f32::from(CELLS));
    let grid = (0..CELLS).flat_map(|i| (0..CELLS).map(move |j| [i, j]));
    let start = grid
        .map(|[i, j]| {
            [
                b.min[0] + (f32::from(i) + 0.5) * step[0],
                b.min[1] + (f32::from(j) + 0.5) * step[1],
            ]
        })
        .map(|p| (p, depth(p)));
    let mut best = start.max_by(|a, b| a.1.total_cmp(&b.1))?;
    for _ in 0..8 {
        let around = [-1.0, 0.0, 1.0]
            .into_iter()
            .flat_map(|x| [-1.0, 0.0, 1.0].map(|y| [x, y]))
            .map(|[x, y]| [best.0[0] + x * step[0], best.0[1] + y * step[1]])
            .map(|p| (p, depth(p)))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        if around.1 > best.1 {
            best = around;
        }
        step = step.map(|s| s / 2.0);
    }
    (best.1 > 0.0).then_some((best.0, 2.0 * best.1))
}
