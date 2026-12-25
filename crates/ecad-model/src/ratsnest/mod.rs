//! The connections that a board still misses, as lines between the copper that they would join.
//!
//! Neither KiCad nor Altium Designer stores these lines: both work them out from the nets and the
//! copper. [`Ratsnest::of`] does the same. The copper of a net that touches is one piece, pours
//! included, and the shortest set of lines that joins all pieces is what is missing. The lines run
//! between the centres of pads and vias, the ends of tracks and the corners of pours.
//!
//! ```
//! use ecad_model::board::{Board, Net, Pad};
//! use ecad_model::ratsnest::Ratsnest;
//! use ecad_model::{Point, geometry::Size};
//!
//! let pad = |x| Pad {
//!     position: Point::from_mm(x, 0.0),
//!     size: Size::new(1_000_000, 1_000_000),
//!     net: Some(0),
//!     ..Pad::default()
//! };
//! let board = Board {
//!     nets: vec![Net { name: "SDA".into(), class: None }],
//!     pads: vec![pad(0.0), pad(9.0), pad(4.0)],
//!     ..Board::default()
//! };
//! let open = Ratsnest::of(&board).open;
//! assert_eq!(open.len(), 2);
//! assert_eq!((open[0].from, open[0].to), (Point::from_mm(0.0, 0.0), Point::from_mm(4.0, 0.0)));
//! ```

use std::collections::HashSet;

use crate::board::{Board, NetId};
use crate::geometry::Point;

mod copper;
mod span;

/// A line between two places of one net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Connection {
    /// The net.
    pub net: NetId,
    /// One end. An open connection has the end with the smaller coordinates first.
    pub from: Point,
    /// The other end. It is the same point where copper on two layers misses a via.
    pub to: Point,
}

/// The lines that show how the nets of a board hang together where no copper does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ratsnest {
    /// Connections that are not routed, by net.
    pub open: Vec<Connection>,
    /// The wires of jumper parts ([`Jumper::drawn`](crate::board::Jumper::drawn)), which do connect.
    pub jumpers: Vec<Connection>,
}

impl Ratsnest {
    /// Works out the lines of `board`. Nets that its source tool hides
    /// ([`Board::net_display`]) are here all the same.
    pub fn of(board: &Board) -> Self {
        let mut open = Vec::new();
        for (net, copper) in copper::by_net(board) {
            let places = copper.pieces(board);
            open.extend(span::shortest(places).into_iter().map(|(a, b)| Connection {
                net,
                from: a.min(b),
                to: a.max(b),
            }));
        }
        open.sort_unstable();
        Self {
            open,
            jumpers: jumpers(board),
        }
    }
}

fn jumpers(board: &Board) -> Vec<Connection> {
    let mut lines = Vec::new();
    for jumper in board.jumpers.iter().filter(|j| j.drawn) {
        let mut seen = HashSet::new();
        let pads = jumper.pads.iter().filter_map(|&i| board.pads.get(i));
        let ends: Vec<_> = pads
            .filter_map(|p| Some((p.net?, p.position)))
            .filter(|end| seen.insert(*end))
            .collect();
        for (k, &(net, from)) in ends.iter().enumerate() {
            let next = ends.iter().skip(k + 1).find(|(other, _)| *other == net);
            lines.extend(next.map(|&(_, to)| Connection { net, from, to }));
        }
    }
    lines
}

#[cfg(test)]
mod tests;
