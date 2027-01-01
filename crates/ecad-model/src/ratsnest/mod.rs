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
//! use ecad_model::{Owner, Point, geometry::Size};
//!
//! let pad = |x| Pad {
//!     position: Point::from_mm(x, 0.0),
//!     size: Size::new(1_000_000, 1_000_000),
//!     net: Some(0),
//!     ..Pad::default()
//! };
//! let board = Board {
//!     nets: vec![Net::new("SDA")],
//!     pads: vec![pad(0.0), pad(9.0), pad(4.0)],
//!     ..Board::default()
//! };
//! let open = Ratsnest::of(&board).open;
//! assert_eq!(open.len(), 2);
//! assert_eq!((open[0].from_owner, open[0].to_owner), (Owner::Pad(0), Owner::Pad(2)));
//! assert_eq!((open[0].from, open[0].to), (Point::from_mm(0.0, 0.0), Point::from_mm(4.0, 0.0)));
//! ```

use std::collections::HashSet;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::Owner;
use crate::board::{Board, NetId};
use crate::geometry::Point;

mod copper;
mod span;
mod split;

/// A line between two places of one net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct Connection {
    /// The net.
    pub net: NetId,
    /// One end. An open connection has the end with the smaller coordinates first.
    pub from: Point,
    /// The other end. It is the same point where copper on two layers misses a via.
    pub to: Point,
    /// What `from` is on: a pad, via, track, zone or graphic.
    pub from_owner: Owner,
    /// What `to` is on.
    pub to_owner: Owner,
}

/// Copper of one net that hangs together, see [`copper_islands`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct Island {
    /// The net.
    pub net: NetId,
    /// Its pads, tracks, vias, zones and graphics, in this order.
    pub items: Vec<Owner>,
}

/// Which copper of each net hangs together, pours included, by net. A net whose pads are all in one island is routed.
///
/// A zone whose fill has several parts, and a pad without a plated hole on both sides, can be in more than one island.
pub fn copper_islands(board: &Board) -> Vec<Island> {
    let mut planes = copper::Planes::of(board);
    let nets = copper::by_net(board).into_iter();
    let islands = nets.flat_map(|(net, copper)| {
        let islands = copper.islands(&mut planes).into_iter();
        islands.map(move |items| Island { net, items })
    });
    islands.collect()
}

/// The lines that show how the nets of a board hang together where no copper does.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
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
        let mut planes = copper::Planes::of(board);
        for (net, copper) in copper::by_net(board) {
            let places = copper.pieces(&mut planes);
            open.extend(span::shortest(places).into_iter().map(|(a, b)| {
                let ends = [(a.at, a.owner), (b.at, b.owner)];
                connection(net, ends[0].min(ends[1]), ends[0].max(ends[1]))
            }));
        }
        open.sort_unstable();
        Self {
            open,
            jumpers: jumpers(board),
        }
    }
}

fn connection(net: NetId, from: (Point, Owner), to: (Point, Owner)) -> Connection {
    Connection {
        net,
        from: from.0,
        to: to.0,
        from_owner: from.1,
        to_owner: to.1,
    }
}

fn jumpers(board: &Board) -> Vec<Connection> {
    let mut lines = Vec::new();
    for jumper in board.jumpers.iter().filter(|j| j.drawn) {
        let mut seen = HashSet::new();
        let pads = jumper.pads.iter().filter_map(|&i| {
            let pad = board.pads.get(i)?;
            Some((pad.net?, (pad.position, Owner::Pad(i))))
        });
        let ends: Vec<_> = pads
            .filter(|&(net, (at, _))| seen.insert((net, at)))
            .collect();
        for (k, &(net, from)) in ends.iter().enumerate() {
            let next = ends.iter().skip(k + 1).find(|(other, _)| *other == net);
            lines.extend(next.map(|&(_, to)| connection(net, from, to)));
        }
    }
    lines
}

#[cfg(test)]
mod tests;
