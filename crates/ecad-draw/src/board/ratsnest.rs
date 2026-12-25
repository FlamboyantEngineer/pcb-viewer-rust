//! The missing connections of a board and the wires of its jumpers as layers of lines.

use ecad_model::Board;
use ecad_model::ratsnest::{Connection, Ratsnest};

use crate::{DrawLayer, HAIRLINE, Item, LayerKind, Prim, Pt, Rgba, pt};

/// Key of the layer of missing connections.
pub const RATSNEST_KEY: &str = "ratsnest";

/// Key of the layer of jumper wires.
pub const JUMPERS_KEY: &str = "jumpers";

/// How the missing connections are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RatsnestLines {
    /// From end to end.
    #[default]
    Straight,
    /// Bent a little to one side, so that lines that would lie on each other come apart.
    Curved,
}

/// Colour of a connection whose net has none: that of KiCad's default theme, less transparent so
/// that a thin line shows on a pour.
const COLOR: Rgba = Rgba([0, 248, 255, 178]);

/// How far the control points of a curved line lie beside its middle, as a part of its length
/// (KiCad's proportion).
const BOW: f32 = 0.1;

/// Chords of a curved line.
const CHORDS: u8 = 16;

/// Half the side of the cross that marks a connection without length, millimetres.
const CROSS: f32 = 0.2;

impl RatsnestLines {
    /// The line between two points.
    pub fn path(self, from: Pt, to: Pt) -> Vec<Pt> {
        match self {
            Self::Straight => vec![from, to],
            Self::Curved => curve(from, to),
        }
    }
}

/// A cubic curve whose two control points are one, to the left of the middle.
fn curve(from: Pt, to: Pt) -> Vec<Pt> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    // To the left as KiCad and its Y axis that points down see it.
    let bend = [from[0] + 0.5 * dx + BOW * dy, from[1] + 0.5 * dy - BOW * dx];
    let place = |i: u8| {
        let t = f32::from(i) / f32::from(CHORDS);
        let u = 1.0 - t;
        let (a, b, c) = (u * u * u, 3.0 * u * t, t * t * t);
        [0, 1].map(|k| a * from[k] + b * bend[k] + c * to[k])
    };
    let mut points: Vec<Pt> = (0..CHORDS).map(place).collect();
    points.push(to);
    points
}

/// The line of a connection, or a cross where both ends are at one point. A cross begins and ends
/// at its middle, which tells it from a line.
fn stroke(connection: &Connection, lines: RatsnestLines) -> Item {
    let (from, to) = (pt(connection.from), pt(connection.to));
    let points = if connection.from == connection.to {
        let arm = |x: f32, y: f32| [from[0] + x * CROSS, from[1] + y * CROSS];
        let arms = [
            arm(1.0, 1.0),
            arm(-1.0, -1.0),
            arm(-1.0, 1.0),
            arm(1.0, -1.0),
        ];
        let mut points = vec![from];
        for end in arms {
            points.extend([end, from]);
        }
        points
    } else {
        lines.path(from, to)
    };
    Item::new(Prim::Stroke {
        points,
        width: HAIRLINE,
        closed: false,
    })
    .net(Some(connection.net))
}

/// The layers of missing connections and of jumper wires, those that have lines.
pub(super) fn layers(board: &Board, lines: Option<RatsnestLines>) -> Vec<DrawLayer> {
    let Some(lines) = lines else {
        return Vec::new();
    };
    let ratsnest = Ratsnest::of(board);
    let shown = &board.net_display;
    let layer = |key, name, shown_first, connections: &[Connection], lines| {
        let mut layer = DrawLayer::new(key, name, LayerKind::Ratsnest, COLOR, shown_first);
        layer.items = connections
            .iter()
            .filter(|c| key == JUMPERS_KEY || !shown.hidden.contains(&c.net))
            .map(|c| {
                let color = shown.colors.get(&c.net).copied();
                stroke(c, lines).color(color.map(Rgba::from))
            })
            .collect();
        layer
    };
    let open = !shown.all_hidden;
    let mut layers = vec![
        layer(RATSNEST_KEY, "Ratsnest", open, &ratsnest.open, lines),
        layer(
            JUMPERS_KEY,
            "Jumpers",
            true,
            &ratsnest.jumpers,
            RatsnestLines::Curved,
        ),
    ];
    layers.retain(|l| !l.items.is_empty());
    layers
}
