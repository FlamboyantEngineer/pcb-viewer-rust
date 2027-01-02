//! A board as it was read, with the source's own ids and rules.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use ecad_model::board::{Board, EdgeContour, ModelSource, NetId};
use ecad_model::geometry::{Contour, PathSegment};
use ecad_model::rules::Rules;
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
    /// Whether ids of tracks and vias stay with their item when the source is saved again. When not,
    /// such as for a place in a file, items are found again by what they are.
    pub stable: bool,
}

/// The id of an item, from the list for its kind in [`BoardIds`].
pub(crate) fn id_at(ids: &[Option<ItemId>], index: usize) -> Option<&ItemId> {
    ids.get(index)?.as_ref()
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

/// A part of the [`Content`] of a board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Area {
    /// Outline, stack-up, plating, finish and jumpers. One item.
    Board,
    /// Parts.
    Components,
    /// Drawings.
    Graphics,
    /// Holes that belong to no pad or via.
    Holes,
    /// Nets and their classes.
    Nets,
    /// Pads.
    Pads,
    /// Rules, differential pairs and xSignals. One item.
    Rules,
    /// Texts.
    Texts,
    /// Tracks.
    Tracks,
    /// Vias.
    Vias,
    /// Zones, without their fill.
    Zones,
}

impl Area {
    /// The name in the JSON form, such as `tracks`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Components => "components",
            Self::Graphics => "graphics",
            Self::Holes => "holes",
            Self::Nets => "nets",
            Self::Pads => "pads",
            Self::Rules => "rules",
            Self::Texts => "texts",
            Self::Tracks => "tracks",
            Self::Vias => "vias",
            Self::Zones => "zones",
        }
    }
}

impl std::fmt::Display for Area {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An area in which two boards differ, see [`Content::differences`]. A changed item is both gone and new.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct Difference {
    /// The area.
    pub area: Area,
    /// How many items of the earlier board are not on this one.
    pub gone: usize,
    /// How many items of this board are not on the earlier one.
    pub new: usize,
}

/// What a board is, without what does not matter to the design: the order of items, names of
/// layers, zone fills and routed lengths, which follow from the rest.
///
/// Two of the same program can be compared; do not store one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content(BTreeMap<Area, Vec<u64>>);

/// How many of `items` are not in `others`. Both are sorted, and an item can be there more than once.
fn missing(items: &[u64], others: &[u64]) -> usize {
    let mut others = others.iter().peekable();
    let found = items.iter().filter(|item| {
        while others.next_if(|other| other < item).is_some() {}
        others.next_if(|other| other == item).is_some()
    });
    items.len() - found.count()
}

impl Content {
    /// The areas in which this board is not the earlier one, and how many items are gone and new in each.
    pub fn differences(&self, earlier: &Self) -> Vec<Difference> {
        let areas = self.0.iter().filter_map(|(&area, items)| {
            let before = earlier.0.get(&area)?;
            (before != items).then(|| Difference {
                area,
                gone: missing(before, items),
                new: missing(items, before),
            })
        });
        areas.collect()
    }
}

/// Items to leave out of a [`Content`], by index. A part goes with all that belongs to it.
#[derive(Default)]
pub(crate) struct Except {
    pub(crate) parts: HashSet<usize>,
    pub(crate) tracks: HashSet<usize>,
    pub(crate) vias: HashSet<usize>,
    pub(crate) nets: HashSet<usize>,
    /// When the outline follows a part, the original indices of contours that stayed in place.
    redrawn: Option<HashMap<EdgeContour, EdgeContour>>,
}

impl Except {
    fn has(&self, component: Option<usize>) -> bool {
        component.is_some_and(|c| self.parts.contains(&c))
    }

    /// A tool can reorder the drawings while moving a part. Match stationary contours by shape
    /// so their plating still counts even when they have a different index on readback.
    pub(crate) fn redraw(&mut self, other: &mut Self, old: &Board, new: &Board) {
        let before = self.redrawn.get_or_insert_default();
        let after = other.redrawn.get_or_insert_default();
        if old.plated_edges.is_empty() || new.plated_edges.is_empty() {
            return;
        }
        // The first drawing can also change the starting vertex and direction of a loop.
        let geometry = |c: &Contour| {
            let mut from = c.start;
            let mut pieces = Vec::with_capacity(c.segments.len());
            for segment in &c.segments {
                let to = segment.end();
                let arc = match *segment {
                    PathSegment::Line { .. } => None,
                    PathSegment::Arc { center, sweep, .. } => {
                        let angle = if from > to { -sweep } else { sweep };
                        Some((center, angle.to_bits()))
                    }
                };
                pieces.push((from.min(to), from.max(to), arc));
                from = to;
            }
            pieces.sort_unstable();
            pieces
        };
        let mut pair = |a: &[Contour], b: &[Contour], edge: fn(usize) -> EdgeContour| {
            let mut keep = |i, j| {
                before.insert(edge(i), edge(i));
                after.insert(edge(j), edge(i));
            };
            let mut original = HashMap::new();
            for (i, c) in a.iter().enumerate() {
                if b.get(i) == Some(c) {
                    keep(i, i);
                } else {
                    original.insert(geometry(c), i);
                }
            }
            for (j, c) in b.iter().enumerate() {
                if a.get(j) != Some(c)
                    && let Some(i) = original.remove(&geometry(c))
                {
                    keep(i, j);
                }
            }
        };
        pair(&old.outlines, &new.outlines, EdgeContour::Outline);
        pair(&old.cutouts, &new.cutouts, EdgeContour::Cutout);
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

    /// The name of a net.
    pub(crate) fn net(&self, net: Option<NetId>) -> Option<&str> {
        Some(self.board.nets.get(net?)?.name.as_str())
    }

    pub(crate) fn track_key(&self, index: usize) -> u64 {
        let t = &self.board.tracks[index];
        let owner = self.owner(t.component);
        hashed(&(t.layer, t.width, &t.shape, self.net(t.net), owner))
    }

    pub(crate) fn via_key(&self, index: usize) -> u64 {
        let v = &self.board.vias[index];
        let sizes = (v.diameter, v.drill, v.span, v.mask, &v.layer_diameters);
        let sizes = (sizes, v.protection);
        hashed(&(v.position, sizes, self.net(v.net), self.owner(v.component)))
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

    /// Whether two readings are the same design: equal boards, the usual case when nobody touched the board meanwhile,
    /// or boards with the same [`Snapshot::content`], which takes longer to find out.
    pub fn same_design(&self, other: &Self) -> bool {
        self == other || self.content() == other.content()
    }

    // Net indices are local to a reading. Keep rule order for tied priorities,
    // but compare the members of each scope by name, including after a reorder.
    fn rules_key(&self) -> u64 {
        let net = |id| self.net(Some(id)).ok_or(id);
        let pairs = self.board.diff_pairs.iter().map(|p| {
            let members = (net(p.positive), net(p.negative));
            hashed(&(&p.name, members, &p.classes, p.source))
        });
        let lengths: Vec<_> = self
            .board
            .length_rules
            .iter()
            .map(|rule| {
                let mut members: Vec<_> = rule.nets.iter().copied().map(net).collect();
                members.sort_unstable();
                let mut signals: Vec<_> = rule.xsignals.iter().collect();
                signals.sort_unstable();
                let scope = (&rule.name, &rule.scope, signals, members);
                let length = (rule.min, rule.target, rule.max, rule.tolerance);
                let delay = (rule.min_delay_ps, rule.max_delay_ps);
                let mode = (rule.kind, rule.within_pairs, rule.enabled, rule.priority);
                hashed(&(scope, length, delay, mode))
            })
            .collect();
        // Signal order is incidental, but the pins of each signal describe its path.
        let signals = self.board.xsignals.iter().map(hashed);
        hashed(&(&self.rules, lengths, sorted(pairs), sorted(signals)))
    }

    /// [`Snapshot::content`] without some items.
    pub(crate) fn content_except(&self, except: &Except) -> Content {
        let b = &self.board;
        let mut out = BTreeMap::new();
        let mut add = |area, items| {
            out.insert(area, items);
        };
        let outline = except
            .redrawn
            .is_none()
            .then_some((&b.outlines, &b.cutouts));
        let shape = (outline, &b.stack_regions, b.thickness);
        let look = (&b.mask_color, &b.silkscreen_color, &b.finish);
        let build = (&b.finish_layers, &b.build, &b.via_spans);
        let planes = (&b.negative_planes, b.plane_clearance);
        let stack = (&b.stackup, b.copper_layer_count, planes, build);
        let edges = b.plated_edges.iter().map(|e| {
            let original = match &except.redrawn {
                Some(kept) if e.contour.get(b).is_some() => kept.get(&e.contour).copied(),
                _ => Some(e.contour),
            };
            if let Some(contour) = original {
                let place = Some((contour, e.part));
                hashed(&(place, e.span, e.thickness, self.net(e.net)))
            } else {
                hashed(&(e.part.is_some(), e.span, e.thickness, self.net(e.net)))
            }
        });
        let plating = (sorted(edges), &b.plating);
        let jumpers = b.jumpers.iter().map(|jumper| {
            let pads = jumper.pads.iter().map(|&id| {
                let Some(pad) = b.pads.get(id) else {
                    return hashed(&("missing", id));
                };
                // A moved part's placement is checked separately with a rounding allowance.
                if let Some(part) = pad.component.filter(|i| except.parts.contains(i)) {
                    let owner = id_at(&self.ids.components, part);
                    return hashed(&(owner, &pad.number, self.net(pad.net)));
                }
                self.pad_key(id)
            });
            hashed(&(jumper.drawn, sorted(pads)))
        });
        let board = (shape, look, stack, plating, sorted(jumpers));
        add(Area::Board, vec![hashed(&board)]);
        add(Area::Rules, vec![self.rules_key()]);
        let nets = b.nets.iter().enumerate();
        let nets = nets.filter(|(i, _)| !except.nets.contains(i));
        let nets = nets.map(|(_, n)| hashed(&(&n.name, &n.class, &n.classes)));
        add(Area::Nets, sorted(nets));
        // The parts with one model share its bytes, which can be many. Nothing changes the board meanwhile, so that an
        // address and a length stand for the same bytes.
        let mut data_hashes: HashMap<(*const u8, usize), u64> = HashMap::new();
        let mut data_hash = |data: &[u8]| {
            let hash = data_hashes.entry((data.as_ptr(), data.len()));
            *hash.or_insert_with(|| {
                let mut hasher = DefaultHasher::new();
                data.hash(&mut hasher);
                hasher.finish()
            })
        };
        let components = b.components.iter().enumerate();
        let components = components.filter(|(i, _)| !except.has(Some(*i)));
        let components = components.map(|(_, c)| {
            let models = c.all_models().map(|m| {
                let source = match &m.source {
                    ModelSource::Embedded { name, data } => hashed(&(name, data_hash(data))),
                    other => hashed(other),
                };
                hashed(&(
                    source, m.format, m.offset, m.rotation, m.scale, m.opacity, m.visible,
                ))
            });
            let models: Vec<_> = models.collect();
            let name = (&c.designator, &c.value, &c.footprint, &c.library, &c.uid);
            let place = (c.position, c.rotation, c.side, c.height);
            let left_out = (c.exclude_from_bom, c.exclude_from_position);
            let flags = (left_out, c.do_not_populate, c.board_only);
            let shown = c.models.len();
            let own = (&c.properties, &c.net_ties);
            hashed(&(name, place, own, shown, models, flags))
        });
        add(Area::Components, sorted(components));
        let pads = b.pads.iter().enumerate();
        let pads = pads.filter(|(_, p)| !except.has(p.component));
        let pads = pads.map(|(i, p)| hashed(&(self.pad_key(i), &p.die, &p.function)));
        add(Area::Pads, sorted(pads));
        let tracks = b.tracks.iter().enumerate();
        let tracks = tracks.filter(|(i, t)| !except.tracks.contains(i) && !except.has(t.component));
        add(Area::Tracks, sorted(tracks.map(|(i, _)| self.track_key(i))));
        let vias = (0..b.vias.len())
            .filter(|i| !except.vias.contains(i) && !except.has(b.vias[*i].component));
        add(Area::Vias, sorted(vias.map(|i| self.via_key(i))));
        let zones = b.zones.iter().filter(|z| !except.has(z.component));
        let zones = zones.map(|z| {
            let area = (z.layer, &z.outline, &z.holes, z.priority, z.keepout);
            hashed(&(
                area,
                &z.settings,
                &z.name,
                self.net(z.net),
                self.owner(z.component),
            ))
        });
        add(Area::Zones, sorted(zones));
        let graphics = b.graphics.iter().filter(|g| !except.has(g.component));
        let graphics = graphics.map(|g| {
            let look = (g.layer, &g.shape, &g.stroke, g.filled, g.clear, g.keepout);
            hashed(&(look, self.net(g.net), self.owner(g.component)))
        });
        add(Area::Graphics, sorted(graphics));
        let texts = b.texts.iter().filter(|t| !except.has(t.component));
        let texts = texts.map(|t| {
            let look = (t.layer, &t.text, t.role, t.knockout, t.frame);
            hashed(&(look, self.owner(t.component)))
        });
        add(Area::Texts, sorted(texts));
        let holes = b.holes.iter().filter(|h| !except.has(h.component));
        let holes = holes.map(|h| {
            let look = (h.position, h.drill, h.span, h.protection);
            hashed(&(look, self.owner(h.component)))
        });
        add(Area::Holes, sorted(holes));
        Content(out)
    }
}
