//! What a burst can change.

use std::collections::{BTreeSet, HashMap};

use ecad_model::board::{Board, ModelSource, Track, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Contour, Coord, PathSegment, Point, Shape, normalize_degrees};
use ecad_model::layer::{Layer, LayerSpan};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::{ItemId, Snapshot};

/// One change of a board. Items are named by the ids of the [`Snapshot`] the change was made for,
/// nets by name.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "do", rename_all = "snake_case"))]
pub enum Change {
    /// Adds a straight or curved track.
    AddTrack {
        /// Copper layer.
        layer: Layer,
        /// Width.
        width: Coord,
        /// [`Shape::Line`] or [`Shape::Arc`].
        shape: Shape,
        /// Net.
        net: Option<String>,
    },
    /// Adds a via.
    AddVia {
        /// Centre.
        position: Point,
        /// Copper diameter.
        diameter: Coord,
        /// Hole diameter.
        drill: Coord,
        /// The copper layers it joins.
        span: LayerSpan,
        /// Net.
        net: Option<String>,
        /// Its mask, hole protection and lands. `None` leaves them to the target, which can have defaults for the board.
        /// [`Snapshot::with`] then shows a plain via: covered by the solder mask, with an open hole and one land for all
        /// layers. A target that cannot write it says so in
        /// [`Target::unsupported`](crate::Target::unsupported) or [`Applied::diagnostics`](crate::Applied::diagnostics).
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        finish: Option<ViaFinish>,
    },
    /// Removes a track.
    RemoveTrack {
        /// The track.
        id: ItemId,
    },
    /// Removes a via.
    RemoveVia {
        /// The via.
        id: ItemId,
    },
    /// Puts a part at another place with everything in its footprint. Its tracks stay.
    MoveComponent {
        /// The part.
        id: ItemId,
        /// The new [`Component::position`](ecad_model::board::Component::position).
        position: Point,
        /// The new [`Component::rotation`](ecad_model::board::Component::rotation).
        rotation: f64,
    },
}

/// The solder mask, hole and lands of a via, as in [`Via`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ViaFinish {
    /// [`Via::mask`].
    pub mask: [ViaMask; 2],
    /// [`Via::protection`].
    pub protection: ViaProtection,
    /// [`Via::layer_diameters`].
    pub layer_diameters: Vec<(Layer, Coord)>,
}

impl ViaFinish {
    /// That of a via.
    pub fn of(via: &Via) -> Self {
        Self {
            mask: via.mask,
            protection: via.protection,
            layer_diameters: via.layer_diameters.clone(),
        }
    }
}

/// A track as pieces that [`Change::AddTrack`] takes: a ring becomes two halves.
fn pieces(shape: &Shape) -> Vec<Shape> {
    let (center, radius, start_angle, sweep) = match *shape {
        Shape::Circle { center, radius } => (center, radius, 0.0, 360.0),
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } if sweep.abs() >= 360.0 && sweep.is_finite() => (center, radius, start_angle, sweep),
        _ => return vec![shape.clone()],
    };
    let half = |start_angle| Shape::Arc {
        center,
        radius,
        start_angle,
        sweep: 180.0_f64.copysign(sweep),
    };
    vec![half(start_angle), half(start_angle + 180.0)]
}

/// Tracks and vias of a board, such as the ones a router made for it, as changes that add them.
/// A via has its finish in the change, also a plain one, so that no default of the target takes its place.
pub fn copper(board: &Board, tracks: &[Track], vias: &[Via]) -> Vec<Change> {
    let name = |net: Option<usize>| Some(board.nets.get(net?)?.name.clone());
    let tracks = tracks.iter().flat_map(|t| {
        let pieces = pieces(&t.shape).into_iter();
        pieces.map(|shape| Change::AddTrack {
            layer: t.layer,
            width: t.width,
            shape,
            net: name(t.net),
        })
    });
    let vias = vias.iter().map(|v| Change::AddVia {
        position: v.position,
        diameter: v.diameter,
        drill: v.drill,
        span: v.span,
        net: name(v.net),
        finish: Some(ViaFinish::of(v)),
    });
    tracks.chain(vias).collect()
}

/// A change that does not go with its board.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ChangeError {
    /// No track, via or part has this id.
    UnknownItem {
        /// The id.
        id: ItemId,
    },
    /// More than one item has this id.
    AmbiguousItem {
        /// The id.
        id: ItemId,
    },
    /// The board has no net of this name.
    UnknownNet {
        /// The name.
        net: String,
    },
    /// The board has no such copper layer.
    UnknownLayer {
        /// The layer.
        layer: Layer,
    },
    /// A track on a plane layer would cut the plane.
    PlaneLayer {
        /// The layer.
        layer: Layer,
    },
    /// The change makes no sense: a size of 0, a place too far away, an arc without a sweep, a new item without an id.
    Invalid {
        /// What is wrong.
        why: String,
    },
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownItem { id } => write!(f, "nothing on the board has the id {id}"),
            Self::AmbiguousItem { id } => write!(f, "more than one item has the id {id}"),
            Self::UnknownNet { net } => write!(f, "the board has no net {net}"),
            Self::UnknownLayer { layer } => {
                write!(f, "the board has no copper layer {}", layer.key())
            }
            Self::PlaneLayer { .. } => f.write_str("a track on a plane layer would cut the plane"),
            Self::Invalid { why } => f.write_str(why),
        }
    }
}

impl std::error::Error for ChangeError {}

/// No place or size is larger than 10 m: what is comes from a mix-up of units.
pub(crate) const LARGEST: Coord = 10_000_000_000;

/// The items and nets of a board by id and name.
pub(crate) struct Lookup<'a> {
    board: &'a Board,
    /// `None` for an id that is there twice.
    components: HashMap<&'a str, Option<usize>>,
    tracks: HashMap<&'a str, Option<usize>>,
    vias: HashMap<&'a str, Option<usize>>,
    nets: HashMap<&'a str, usize>,
    layers: Vec<Layer>,
}

fn find(ids: &HashMap<&str, Option<usize>>, id: &str) -> Result<usize, ChangeError> {
    match ids.get(id) {
        Some(Some(index)) => Ok(*index),
        Some(None) => Err(ChangeError::AmbiguousItem { id: id.to_owned() }),
        None => Err(ChangeError::UnknownItem { id: id.to_owned() }),
    }
}

fn invalid(why: impl Into<String>) -> ChangeError {
    ChangeError::Invalid { why: why.into() }
}

impl<'a> Lookup<'a> {
    pub(crate) fn new(on: &'a Snapshot) -> Self {
        fn by_id(ids: &[Option<ItemId>], count: usize) -> HashMap<&str, Option<usize>> {
            let mut out = HashMap::new();
            for (i, id) in ids.iter().take(count).enumerate() {
                if let Some(id) = id {
                    out.entry(id.as_str())
                        .and_modify(|index| *index = None)
                        .or_insert(Some(i));
                }
            }
            out
        }
        let board = &on.board;
        let nets = board.nets.iter().enumerate().rev();
        Self {
            components: by_id(&on.ids.components, board.components.len()),
            tracks: by_id(&on.ids.tracks, board.tracks.len()),
            vias: by_id(&on.ids.vias, board.vias.len()),
            nets: nets.map(|(i, net)| (net.name.as_str(), i)).collect(),
            layers: board.copper_layers(),
            board,
        }
    }

    /// The index of a part, by id.
    pub(crate) fn component(&self, id: &str) -> Result<usize, ChangeError> {
        find(&self.components, id)
    }

    pub(crate) fn track(&self, id: &str) -> Result<usize, ChangeError> {
        find(&self.tracks, id)
    }

    pub(crate) fn via(&self, id: &str) -> Result<usize, ChangeError> {
        find(&self.vias, id)
    }

    fn net(&self, net: Option<&str>) -> Result<Option<usize>, ChangeError> {
        let Some(net) = net else { return Ok(None) };
        let id = self.nets.get(net).copied();
        id.map(Some).ok_or_else(|| ChangeError::UnknownNet {
            net: net.to_owned(),
        })
    }

    /// Whether a change can be made on this board: its items and net are there, and its places, sizes
    /// and layers make sense.
    pub(crate) fn fits(&self, change: &Change) -> Result<(), ChangeError> {
        let known = |layer: Layer| {
            let there = self.layers.contains(&layer);
            there
                .then_some(())
                .ok_or(ChangeError::UnknownLayer { layer })
        };
        let far = |p: Point| p.x.unsigned_abs().max(p.y.unsigned_abs()) > LARGEST as u64;
        let fail = |why: &str| Err(invalid(why));
        match change {
            Change::RemoveTrack { id } => self.track(id).map(drop),
            Change::RemoveVia { id } => self.via(id).map(drop),
            Change::MoveComponent {
                id,
                position,
                rotation,
            } => {
                self.component(id)?;
                if !rotation.is_finite() {
                    return fail("the rotation is not a number");
                }
                if far(*position) {
                    return fail("the place is more than 10 m away");
                }
                Ok(())
            }
            Change::AddTrack {
                layer,
                width,
                shape,
                net,
            } => {
                self.net(net.as_deref())?;
                known(*layer)?;
                if self.board.negative_planes.contains(layer) {
                    return Err(ChangeError::PlaneLayer { layer: *layer });
                }
                if *width <= 0 || *width > LARGEST {
                    return fail("a track needs a width");
                }
                match *shape {
                    Shape::Line { start, end } if far(start) || far(end) => {
                        fail("the track is more than 10 m away")
                    }
                    Shape::Line { .. } => Ok(()),
                    Shape::Arc { center, radius, .. } if far(center) || radius > LARGEST => {
                        fail("the arc is more than 10 m away")
                    }
                    Shape::Arc {
                        radius,
                        start_angle,
                        sweep,
                        ..
                    } => {
                        // Files and tools take an arc that ends where it starts for a full circle.
                        let long = radius as f64 * sweep.to_radians().abs() >= 1.0;
                        if radius > 0 && start_angle.is_finite() && long && sweep.abs() < 360.0 {
                            Ok(())
                        } else {
                            fail(
                                "an arc needs a radius, and a sweep that is more than nothing and less than a full turn",
                            )
                        }
                    }
                    _ => fail("a track is a line or an arc"),
                }
            }
            Change::AddVia {
                position,
                diameter,
                drill,
                span,
                net,
                ..
            } => {
                self.net(net.as_deref())?;
                known(span.from)?;
                known(span.to)?;
                if span.from == span.to {
                    return fail("a via joins two copper layers of the board");
                }
                if *drill <= 0 || diameter <= drill || *diameter > LARGEST {
                    return fail("a via needs a hole, and copper that is wider");
                }
                if far(*position) {
                    return fail("the via is more than 10 m away");
                }
                Ok(())
            }
        }
    }
}

/// The items a change made or moved, as indices into the board that [`Snapshot::with`] gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    Track(usize),
    Via(usize),
    Component(usize),
    Nothing,
}

/// A board after changes.
pub(crate) struct After {
    pub(crate) board: Snapshot,
    /// What each change made.
    pub(crate) made: Vec<Made>,
    /// The places that the first tracks and vias had before. The others are new.
    pub(crate) was_track: Vec<usize>,
    pub(crate) was_via: Vec<usize>,
}

impl Snapshot {
    /// Whether [`Snapshot::with`] can make these changes, without making them.
    ///
    /// # Errors
    /// When a change does not go with this board. See [`ChangeError`].
    pub fn check(&self, changes: &[Change]) -> Result<(), ChangeError> {
        let lookup = Lookup::new(self);
        changes.iter().try_for_each(|change| lookup.fits(change))
    }

    /// The board after `changes`. New items have no id, and
    /// [`Board::lengths`](ecad_model::board::Board::lengths) is empty: call
    /// [`Board::update_lengths`] when you need it.
    ///
    /// # Errors
    /// When a change does not go with this board. See [`ChangeError`].
    pub fn with(&self, changes: &[Change]) -> Result<Snapshot, ChangeError> {
        let after = self.made(changes).map_err(|(_, error)| error)?;
        Ok(after.board)
    }

    /// [`Snapshot::with`], and what each change made. The error has the place of its change in the list.
    pub(crate) fn made(&self, changes: &[Change]) -> Result<After, (usize, ChangeError)> {
        let lookup = Lookup::new(self);
        let mut out = self.clone();
        let mut moves = HashMap::new();
        out.ids.components.resize(out.board.components.len(), None);
        let (mut tracks, mut vias) = (Vec::new(), Vec::new());
        let mut gone = (BTreeSet::new(), BTreeSet::new());
        let mut made = Vec::with_capacity(changes.len());
        for (place, change) in changes.iter().enumerate() {
            let here = |error| (place, error);
            lookup.fits(change).map_err(here)?;
            made.push(match change {
                Change::AddTrack {
                    layer,
                    width,
                    shape,
                    net,
                } => {
                    tracks.push(Track {
                        layer: *layer,
                        width: *width,
                        shape: shape.clone(),
                        net: lookup.net(net.as_deref()).map_err(here)?,
                        component: None,
                        id: None,
                    });
                    Made::Track(tracks.len() - 1)
                }
                Change::AddVia {
                    position,
                    diameter,
                    drill,
                    span,
                    net,
                    finish,
                } => {
                    let finish = finish.clone().unwrap_or_default();
                    vias.push(Via {
                        position: *position,
                        diameter: *diameter,
                        drill: *drill,
                        span: *span,
                        net: lookup.net(net.as_deref()).map_err(here)?,
                        mask: finish.mask,
                        layer_diameters: finish.layer_diameters,
                        protection: finish.protection,
                        component: None,
                        id: None,
                    });
                    Made::Via(vias.len() - 1)
                }
                Change::RemoveTrack { id } => {
                    gone.0.insert(lookup.track(id).map_err(here)?);
                    Made::Nothing
                }
                Change::RemoveVia { id } => {
                    gone.1.insert(lookup.via(id).map_err(here)?);
                    Made::Nothing
                }
                Change::MoveComponent {
                    id,
                    position,
                    rotation,
                } => {
                    let index = lookup.component(id).map_err(here)?;
                    // The last of several moves of a part counts.
                    moves.insert(index, (*position, *rotation));
                    Made::Component(index)
                }
            });
        }
        move_components(&mut out, &moves);
        remove(&mut out.board.tracks, &mut out.ids.tracks, &gone.0);
        remove(&mut out.board.vias, &mut out.ids.vias, &gone.1);
        let left = |count: usize, gone: &BTreeSet<usize>| {
            (0..count).filter(|i| !gone.contains(i)).collect()
        };
        let was_track = left(self.board.tracks.len(), &gone.0);
        let was_via = left(self.board.vias.len(), &gone.1);
        for made in &mut made {
            match made {
                Made::Track(i) => *i += out.board.tracks.len(),
                Made::Via(i) => *i += out.board.vias.len(),
                _ => {}
            }
        }
        out.board.tracks.extend(tracks);
        out.board.vias.extend(vias);
        out.board.lengths = ecad_model::length::Lengths::default();
        Ok(After {
            board: out,
            made,
            was_track,
            was_via,
        })
    }

    /// The changes that take `changes` back, for the board they were applied to. `added` has the ids that the
    /// new tracks and vias got, in the order of the changes that add them.
    ///
    /// # Errors
    /// When a change does not go with this board, or an id is missing.
    pub fn inverse(
        &self,
        changes: &[Change],
        added: &[ItemId],
    ) -> Result<Vec<Change>, ChangeError> {
        let mut added = added.iter();
        let mut next = || {
            added.next().cloned().ok_or_else(|| ChangeError::Invalid {
                why: "a new item has no id".to_owned(),
            })
        };
        let lookup = Lookup::new(self);
        let mut out = Vec::with_capacity(changes.len());
        let mut seen = std::collections::HashSet::new();
        for change in changes {
            if let Change::RemoveTrack { id }
            | Change::RemoveVia { id }
            | Change::MoveComponent { id, .. } = change
                && !seen.insert((std::mem::discriminant(change), id))
            {
                continue;
            }
            let back = match change {
                Change::AddTrack { .. } => vec![Change::RemoveTrack { id: next()? }],
                Change::AddVia { .. } => vec![Change::RemoveVia { id: next()? }],
                Change::RemoveTrack { id } => {
                    let track = &self.board.tracks[lookup.track(id)?];
                    copper(&self.board, std::slice::from_ref(track), &[])
                }
                Change::RemoveVia { id } => {
                    let via = &self.board.vias[lookup.via(id)?];
                    copper(&self.board, &[], std::slice::from_ref(via))
                }
                Change::MoveComponent { id, .. } => {
                    let part = &self.board.components[lookup.component(id)?];
                    vec![Change::MoveComponent {
                        id: id.clone(),
                        position: part.position,
                        rotation: part.rotation,
                    }]
                }
            };
            out.extend(back);
        }
        Ok(out)
    }
}

fn remove<T>(items: &mut Vec<T>, ids: &mut Vec<Option<ItemId>>, gone: &BTreeSet<usize>) {
    ids.resize(items.len(), None);
    keep(items, gone);
    keep(ids, gone);
}

/// Removes items by their places.
fn keep<T>(items: &mut Vec<T>, gone: &BTreeSet<usize>) {
    let mut index = 0;
    items.retain(|_| {
        index += 1;
        !gone.contains(&(index - 1))
    });
}

fn map_contour(contour: &mut Contour, f: &impl Fn(Point) -> Point) {
    contour.start = f(contour.start);
    for segment in &mut contour.segments {
        match segment {
            PathSegment::Line { to } => *to = f(*to),
            PathSegment::Arc { center, to, .. } => {
                *center = f(*center);
                *to = f(*to);
            }
        }
    }
}

/// Moves parts, by index, to a place and an angle.
fn move_components(on: &mut Snapshot, moves: &HashMap<usize, (Point, f64)>) {
    if moves.is_empty() {
        return;
    }
    let board = &mut on.board;
    let mut motions = HashMap::new();
    for (&index, &(position, rotation)) in moves {
        let part = &mut board.components[index];
        let from = part.position;
        let turn = normalize_degrees(rotation - part.rotation);
        part.position = position;
        part.rotation = normalize_degrees(rotation);
        let place = move |p: Point| position + (p - from).rotated(Point::ZERO, turn);
        for model in part.all_models_mut() {
            if let ModelSource::Extruded { outline, .. } = &mut model.source {
                map_contour(outline, &place);
            }
        }
        motions.insert(index, (place, turn));
    }
    let motion = |part: Option<usize>| motions.get(&part?);
    for pad in &mut board.pads {
        if let Some((place, turn)) = motion(pad.component) {
            pad.position = place(pad.position);
            pad.rotation = normalize_degrees(pad.rotation + turn);
        }
    }
    for via in &mut board.vias {
        if let Some((place, _)) = motion(via.component) {
            via.position = place(via.position);
        }
    }
    for hole in &mut board.holes {
        if let Some((place, turn)) = motion(hole.component) {
            // The drill of a hole has its angle and offset on the axes of the board.
            hole.position = place(hole.position);
            hole.drill.offset = hole.drill.offset.rotated(Point::ZERO, *turn);
            hole.drill.slot_rotation = normalize_degrees(hole.drill.slot_rotation + turn);
        }
    }
    for track in &mut board.tracks {
        if let Some((place, turn)) = motion(track.component) {
            track.shape = track.shape.mapped(place, *turn, false);
        }
    }
    for graphic in &mut board.graphics {
        if let Some((place, turn)) = motion(graphic.component) {
            graphic.shape = graphic.shape.mapped(place, *turn, false);
        }
    }
    for text in &mut board.texts {
        if let Some((place, turn)) = motion(text.component) {
            text.text.position = place(text.text.position);
            text.text.rotation = normalize_degrees(text.text.rotation + turn);
        }
    }
    for zone in &mut board.zones {
        let Some((place, _)) = motion(zone.component) else {
            continue;
        };
        let fills = zone.fill.iter_mut();
        let fills = fills.flat_map(|p| std::iter::once(&mut p.outline).chain(&mut p.holes));
        for contour in std::iter::once(&mut zone.outline)
            .chain(&mut zone.holes)
            .chain(fills)
        {
            map_contour(contour, place);
        }
    }
}
