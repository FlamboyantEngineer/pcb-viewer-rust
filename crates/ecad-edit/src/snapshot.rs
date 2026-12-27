//! A board as it was read, with the source's own ids and rules.

use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use ecad_model::board::{Board, DiffPair, ModelSource, NetId};
use ecad_model::geometry::Coord;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// The name of an item in its source, such as KiCad's `uuid`.
pub type ItemId = String;

/// The ids of a board's items: each list goes with the list of the same name in
/// [`Board`]. An item past the end of its list has no id.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct BoardIds {
    /// Ids of [`Board::components`]. These always stay with their part. A part without one, such as a locked
    /// part, cannot be moved.
    pub components: Vec<Option<ItemId>>,
    /// Ids of [`Board::tracks`].
    pub tracks: Vec<Option<ItemId>>,
    /// Ids of [`Board::vias`].
    pub vias: Vec<Option<ItemId>>,
    /// The parts that [`Board::vias`] belong to, as indices into [`Board::components`]. Such a via moves with
    /// its part.
    pub via_parts: Vec<Option<usize>>,
    /// Whether ids of tracks and vias stay with their item when the source is saved again. When not,
    /// such as for a place in a file, items are found again by what they are.
    pub stable: bool,
}

/// Sizes of the copper of a net, in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct NetRule {
    /// Least distance to other nets.
    pub clearance: Coord,
    /// Preferred track width.
    pub track_width: Coord,
    /// Preferred copper diameter of vias.
    pub via_diameter: Coord,
    /// Preferred hole diameter of vias.
    pub via_drill: Coord,
    /// Sizes for the two nets of a differential pair, when the source has them.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub pair: Option<PairRule>,
}

/// Sizes of the tracks of a differential pair, in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PairRule {
    /// Preferred width of both tracks.
    pub width: Coord,
    /// Preferred space between the two. The two nets of a pair may come this near to each other where their clearance
    /// is larger.
    pub gap: Coord,
}

impl Default for NetRule {
    /// 0.2 mm tracks and clearance, 0.6 mm vias with a 0.3 mm hole.
    fn default() -> Self {
        Self {
            clearance: 200_000,
            track_width: 200_000,
            via_diameter: 600_000,
            via_drill: 300_000,
            pair: None,
        }
    }
}

/// The rules of a board that new copper has to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Rules {
    /// For nets whose class is not in `classes`.
    pub default: NetRule,
    /// By [`Net::class`](ecad_model::board::Net::class).
    pub classes: BTreeMap<String, NetRule>,
    /// Least distance of copper to the board edge.
    pub edge_clearance: Coord,
    /// Least distance between the walls of two holes.
    pub hole_to_hole: Coord,
}

impl Default for Rules {
    /// [`NetRule::default`], 0.3 mm to the edge and 0.25 mm between holes.
    fn default() -> Self {
        Self {
            default: NetRule::default(),
            classes: BTreeMap::new(),
            edge_clearance: 300_000,
            hole_to_hole: 250_000,
        }
    }
}

impl Rules {
    /// The sizes for a net.
    pub fn of(&self, board: &Board, net: Option<NetId>) -> &NetRule {
        net.and_then(|n| board.nets.get(n)?.class.as_ref())
            .and_then(|class| self.classes.get(class))
            .unwrap_or(&self.default)
    }

    /// The least distance between copper of two nets: the larger clearance of the two, or the gap of their pair where
    /// that is less.
    pub fn clearance(&self, board: &Board, [a, b]: [Option<NetId>; 2]) -> Coord {
        let rules = [a, b].map(|net| self.of(board, net));
        let clearance = rules[0].clearance.max(rules[1].clearance);
        let (Some(a), Some(b)) = (a, b) else {
            return clearance;
        };
        let Some(gap) = rules
            .iter()
            .filter_map(|rule| rule.pair)
            .map(|pair| pair.gap)
            .max()
        else {
            return clearance;
        };
        let halves = |pair: &DiffPair| [[a, b], [b, a]].contains(&[pair.positive, pair.negative]);
        if gap < clearance && board.diff_pairs.iter().any(halves) {
            gap
        } else {
            clearance
        }
    }
}

/// A board as it was read at one moment.
///
/// To keep one as JSON, turn on the feature `float_roundtrip` of `serde_json`: without it, some angles come back one bit
/// off, and the board counts as changed.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Snapshot {
    /// The board.
    pub board: Board,
    /// The source's ids of its items.
    pub ids: BoardIds,
    /// Its rules.
    pub rules: Rules,
}

/// What a board is, without what does not matter to the design: the order of items, names of
/// layers, zone fills and routed lengths, which follow from the rest.
///
/// Two of the same program can be compared; do not store one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content(BTreeMap<&'static str, Vec<u64>>);

impl Content {
    /// What differs, such as `tracks`.
    pub fn differences(&self, other: &Self) -> Vec<&'static str> {
        let mut out: Vec<_> = self
            .0
            .iter()
            .filter(|(area, items)| other.0.get(*area) != Some(items))
            .map(|(area, _)| *area)
            .collect();
        out.sort_unstable();
        out
    }
}

/// Items to leave out of a [`Content`], by index. A part goes with all that belongs to it.
#[derive(Default)]
pub(crate) struct Except {
    pub(crate) parts: HashSet<usize>,
    pub(crate) tracks: HashSet<usize>,
    pub(crate) vias: HashSet<usize>,
    pub(crate) nets: HashSet<usize>,
}

impl Except {
    fn has(&self, component: Option<usize>) -> bool {
        component.is_some_and(|c| self.parts.contains(&c))
    }
}

pub(crate) fn hashed(value: &impl std::fmt::Debug) -> u64 {
    struct Into<'a>(&'a mut DefaultHasher);
    impl std::fmt::Write for Into<'_> {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }
    let mut hasher = DefaultHasher::new();
    // The hasher takes every write.
    let _ = std::fmt::Write::write_fmt(&mut Into(&mut hasher), format_args!("{value:?}"));
    hasher.finish()
}

fn sorted(items: impl Iterator<Item = u64>) -> Vec<u64> {
    let mut out: Vec<_> = items.collect();
    out.sort_unstable();
    out
}

impl Snapshot {
    /// A snapshot of its parts.
    pub fn new(board: Board, ids: BoardIds, rules: Rules) -> Self {
        Self { board, ids, rules }
    }

    /// The part a via belongs to.
    pub(crate) fn via_part(&self, via: usize) -> Option<usize> {
        self.ids.via_parts.get(via).copied().flatten()
    }

    /// The name of a net.
    pub(crate) fn net(&self, net: Option<NetId>) -> Option<&str> {
        Some(self.board.nets.get(net?)?.name.as_str())
    }

    pub(crate) fn track_key(&self, index: usize) -> u64 {
        let t = &self.board.tracks[index];
        hashed(&(t.layer, t.width, &t.shape, self.net(t.net)))
    }

    pub(crate) fn via_key(&self, index: usize) -> u64 {
        let v = &self.board.vias[index];
        let sizes = (v.diameter, v.drill, v.span, v.mask, &v.layer_diameters);
        let sizes = (sizes, v.protection);
        hashed(&(v.position, sizes, self.net(v.net)))
    }

    pub(crate) fn pad_key(&self, index: usize) -> u64 {
        let p = &self.board.pads[index];
        let owner = self.owner(p.component);
        let shape = (&p.shape, p.size, &p.layer_overrides, p.copper, p.drill);
        let place = (p.position, p.rotation, p.kind);
        let mask = (
            p.mask,
            p.paste,
            p.mask_margin,
            p.paste_margin,
            p.paste_margin_ratio,
        );
        hashed(&(owner, &p.number, place, shape, mask, self.net(p.net)))
    }

    fn owner(&self, component: Option<usize>) -> Option<(&str, ecad_model::geometry::Point)> {
        let c = self.board.components.get(component?)?;
        Some((c.designator.as_str(), c.position))
    }

    /// What the board is, for telling whether someone changed the design.
    pub fn content(&self) -> Content {
        self.content_except(&Except::default())
    }

    /// [`Snapshot::content`] without some items.
    pub(crate) fn content_except(&self, except: &Except) -> Content {
        let b = &self.board;
        let mut out = BTreeMap::new();
        let mut add = |area, items| {
            out.insert(area, items);
        };
        let shape = (&b.outlines, &b.cutouts, &b.stack_regions, b.thickness);
        let look = (&b.mask_color, &b.silkscreen_color, &b.finish);
        let build = (&b.finish_layers, &b.build, &b.via_spans);
        let stack = (&b.stackup, b.copper_layer_count, &b.negative_planes, build);
        let edges = b.plated_edges.iter().map(|e| {
            let place = (e.contour, e.part, e.span, e.thickness);
            hashed(&(place, self.net(e.net)))
        });
        let plating = (sorted(edges), &b.plating);
        add("board", vec![hashed(&(shape, look, stack, plating))]);
        add("rules", vec![hashed(&(&self.rules, &b.length_rules))]);
        let nets = b.nets.iter().enumerate();
        let nets = nets.filter(|(i, _)| !except.nets.contains(i));
        let nets = nets.map(|(_, n)| hashed(&(&n.name, &n.class)));
        add("nets", sorted(nets));
        let components = b.components.iter().enumerate();
        let components = components.filter(|(i, _)| !except.has(Some(*i)));
        let components = components.map(|(_, c)| {
            let models = c.all_models().map(|m| {
                let source = match &m.source {
                    ModelSource::Embedded { name, data } => {
                        let mut hasher = DefaultHasher::new();
                        data.hash(&mut hasher);
                        hashed(&(name, hasher.finish()))
                    }
                    other => hashed(other),
                };
                hashed(&(
                    source, m.format, m.offset, m.rotation, m.scale, m.opacity, m.visible,
                ))
            });
            let models: Vec<_> = models.collect();
            let name = (&c.designator, &c.value, &c.footprint, &c.library, &c.uid);
            let place = (c.position, c.rotation, c.side, c.height);
            let flags = (c.exclude_from_bom, c.do_not_populate, c.board_only);
            let shown = c.models.len();
            hashed(&(name, place, &c.properties, shown, models, flags))
        });
        add("components", sorted(components));
        let pads = b.pads.iter().enumerate();
        let pads = pads.filter(|(_, p)| !except.has(p.component));
        let pads = pads.map(|(i, p)| hashed(&(self.pad_key(i), &p.die)));
        add("pads", sorted(pads));
        let tracks = b.tracks.iter().enumerate();
        let tracks = tracks.filter(|(i, t)| !except.tracks.contains(i) && !except.has(t.component));
        add("tracks", sorted(tracks.map(|(i, _)| self.track_key(i))));
        let vias = (0..b.vias.len())
            .filter(|i| !except.vias.contains(i) && !except.has(self.via_part(*i)));
        add("vias", sorted(vias.map(|i| self.via_key(i))));
        let zones = b.zones.iter().filter(|z| !except.has(z.component));
        let zones = zones.map(|z| {
            let area = (z.layer, &z.outline, &z.holes, z.priority, z.keepout);
            hashed(&(area, &z.name, self.net(z.net), self.owner(z.component)))
        });
        add("zones", sorted(zones));
        let graphics = b.graphics.iter().filter(|g| !except.has(g.component));
        let graphics = graphics.map(|g| {
            let look = (g.layer, &g.shape, &g.stroke, g.filled, g.clear, g.keepout);
            hashed(&(look, self.net(g.net), self.owner(g.component)))
        });
        add("graphics", sorted(graphics));
        let texts = b.texts.iter().filter(|t| !except.has(t.component));
        let texts = texts.map(|t| {
            let look = (t.layer, &t.text, t.role, t.knockout, t.frame);
            hashed(&(look, self.owner(t.component)))
        });
        add("texts", sorted(texts));
        add("holes", sorted(b.holes.iter().map(hashed)));
        Content(out)
    }
}
