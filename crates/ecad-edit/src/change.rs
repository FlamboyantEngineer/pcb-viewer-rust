//! What a burst can change.

use std::collections::BTreeSet;

use ecad_model::board::{Board, ModelSource, Track, Via, ViaMask};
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

/// Tracks and vias of a board, such as the ones a router made for it, as changes that add them.
pub fn copper(board: &Board, tracks: &[Track], vias: &[Via]) -> Vec<Change> {
    let name = |net: Option<usize>| Some(board.nets.get(net?)?.name.clone());
    let tracks = tracks.iter().map(|t| Change::AddTrack {
        layer: t.layer,
        width: t.width,
        shape: t.shape.clone(),
        net: name(t.net),
    });
    let vias = vias.iter().map(|v| Change::AddVia {
        position: v.position,
        diameter: v.diameter,
        drill: v.drill,
        span: v.span,
        net: name(v.net),
    });
    tracks.chain(vias).collect()
}

/// A change that does not go with its board.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum ChangeError {
    /// No track, via or part has this id.
    UnknownItem {
        /// The id.
        id: ItemId,
    },
    /// The board has no net of this name.
    UnknownNet {
        /// The name.
        net: String,
    },
    /// The change makes no sense: a size of 0, a layer that the board does not have.
    Invalid {
        /// What is wrong.
        why: String,
    },
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownItem { id } => write!(f, "nothing on the board has the id {id}"),
            Self::UnknownNet { net } => write!(f, "the board has no net {net}"),
            Self::Invalid { why } => f.write_str(why),
        }
    }
}

impl std::error::Error for ChangeError {}

fn find(ids: &[Option<ItemId>], id: &str) -> Result<usize, ChangeError> {
    let found = ids.iter().position(|i| i.as_deref() == Some(id));
    found.ok_or_else(|| ChangeError::UnknownItem { id: id.to_owned() })
}

/// The items a change made or moved, as indices into the board that [`Snapshot::with`] gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Made {
    Track(usize),
    Via(usize),
    Component(usize),
    Nothing,
}

impl Snapshot {
    /// The index of a part, by id.
    pub(crate) fn component(&self, id: &str) -> Result<usize, ChangeError> {
        find(&self.ids.components, id)
    }

    pub(crate) fn track(&self, id: &str) -> Result<usize, ChangeError> {
        find(&self.ids.tracks, id)
    }

    pub(crate) fn via(&self, id: &str) -> Result<usize, ChangeError> {
        find(&self.ids.vias, id)
    }

    /// The board after `changes`. New items have no id, and
    /// [`Board::lengths`](ecad_model::board::Board::lengths) is empty: call
    /// [`Board::update_lengths`] when you need it.
    ///
    /// # Errors
    /// When a change does not go with this board. See [`ChangeError`].
    pub fn with(&self, changes: &[Change]) -> Result<Snapshot, ChangeError> {
        self.made(changes).map(|(after, _)| after)
    }

    /// [`Snapshot::with`], and what each change made.
    pub(crate) fn made(&self, changes: &[Change]) -> Result<(Snapshot, Vec<Made>), ChangeError> {
        let mut out = self.clone();
        out.ids.components.resize(out.board.components.len(), None);
        let (mut tracks, mut vias) = (Vec::new(), Vec::new());
        let mut gone = (Vec::new(), Vec::new());
        let mut made = Vec::with_capacity(changes.len());
        for change in changes {
            self.fits(change)?;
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
                        net: self.net_id(net.as_deref())?,
                        component: None,
                    });
                    Made::Track(tracks.len() - 1)
                }
                Change::AddVia {
                    position,
                    diameter,
                    drill,
                    span,
                    net,
                } => {
                    vias.push(Via {
                        position: *position,
                        diameter: *diameter,
                        drill: *drill,
                        span: *span,
                        net: self.net_id(net.as_deref())?,
                        mask: [ViaMask::Covered; 2],
                        layer_diameters: Vec::new(),
                    });
                    Made::Via(vias.len() - 1)
                }
                Change::RemoveTrack { id } => {
                    gone.0.push(self.track(id)?);
                    Made::Nothing
                }
                Change::RemoveVia { id } => {
                    gone.1.push(self.via(id)?);
                    Made::Nothing
                }
                Change::MoveComponent {
                    id,
                    position,
                    rotation,
                } => {
                    let index = self.component(id)?;
                    move_component(&mut out, index, *position, *rotation);
                    Made::Component(index)
                }
            });
        }
        remove(&mut out.board.tracks, &mut out.ids.tracks, gone.0);
        for via in gone.1.iter().collect::<BTreeSet<_>>().into_iter().rev() {
            if *via < out.ids.via_parts.len() {
                out.ids.via_parts.remove(*via);
            }
        }
        remove(&mut out.board.vias, &mut out.ids.vias, gone.1);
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
        Ok((out, made))
    }

    fn net_id(&self, net: Option<&str>) -> Result<Option<usize>, ChangeError> {
        let Some(net) = net else { return Ok(None) };
        let id = self.board.net_by_name(net);
        id.map(Some).ok_or_else(|| ChangeError::UnknownNet {
            net: net.to_owned(),
        })
    }

    /// Whether a change can be made on this board: its items and net are there, and its sizes and
    /// layers make sense.
    pub(crate) fn fits(&self, change: &Change) -> Result<(), ChangeError> {
        match change {
            Change::AddTrack { net, .. } | Change::AddVia { net, .. } => {
                self.net_id(net.as_deref()).map(drop)
            }
            Change::RemoveTrack { id } => self.track(id).map(drop),
            Change::RemoveVia { id } => self.via(id).map(drop),
            Change::MoveComponent { id, .. } => self.component(id).map(drop),
        }?;
        let invalid = |why: &str| {
            Err(ChangeError::Invalid {
                why: why.to_owned(),
            })
        };
        let known = |layer: Layer| self.board.copper_layers().contains(&layer);
        match change {
            Change::AddTrack { layer, .. } if !known(*layer) => {
                invalid(&format!("the board has no copper layer {}", layer.key()))
            }
            Change::AddTrack { layer, .. } if self.board.negative_planes.contains(layer) => {
                invalid("a track on a plane layer would cut the plane")
            }
            Change::AddTrack { width, .. } if *width <= 0 => invalid("a track needs a width"),
            Change::AddTrack { shape, .. } => match shape {
                Shape::Line { .. } => Ok(()),
                Shape::Arc { sweep, radius, .. } if sweep.is_finite() && *radius > 0 => Ok(()),
                _ => invalid("a track is a line or an arc"),
            },
            Change::AddVia { span, .. } if !known(span.from) || !known(span.to) => {
                invalid("a via joins copper layers of the board")
            }
            Change::AddVia {
                diameter, drill, ..
            } if *drill <= 0 || diameter <= drill => {
                invalid("a via needs a hole, and copper that is wider")
            }
            Change::MoveComponent { rotation, .. } if !rotation.is_finite() => {
                invalid("the rotation is not a number")
            }
            _ => Ok(()),
        }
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
        let mut out = Vec::with_capacity(changes.len());
        for change in changes {
            let back = match change {
                Change::AddTrack { .. } => vec![Change::RemoveTrack { id: next()? }],
                Change::AddVia { .. } => vec![Change::RemoveVia { id: next()? }],
                Change::RemoveTrack { id } => {
                    let track = &self.board.tracks[self.track(id)?];
                    copper(&self.board, std::slice::from_ref(track), &[])
                }
                Change::RemoveVia { id } => {
                    let via = &self.board.vias[self.via(id)?];
                    copper(&self.board, &[], std::slice::from_ref(via))
                }
                Change::MoveComponent { id, .. } => {
                    let part = &self.board.components[self.component(id)?];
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

fn remove<T>(items: &mut Vec<T>, ids: &mut Vec<Option<ItemId>>, mut gone: Vec<usize>) {
    ids.resize(items.len(), None);
    gone.sort_unstable();
    gone.dedup();
    for index in gone.into_iter().rev() {
        items.remove(index);
        ids.remove(index);
    }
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

fn move_component(on: &mut Snapshot, index: usize, position: Point, rotation: f64) {
    let board = &mut on.board;
    let part = &mut board.components[index];
    let from = part.position;
    let turn = normalize_degrees(rotation - part.rotation);
    part.position = position;
    part.rotation = normalize_degrees(rotation);
    let place = |p: Point| position + (p - from).rotated(Point::ZERO, turn);
    for model in &mut part.models {
        if let ModelSource::Extruded { outline, .. } = &mut model.source {
            map_contour(outline, &place);
        }
    }
    let own = Some(index);
    for pad in board.pads.iter_mut().filter(|p| p.component == own) {
        pad.position = place(pad.position);
        pad.rotation = normalize_degrees(pad.rotation + turn);
    }
    for (via, _) in std::iter::zip(&mut board.vias, &on.ids.via_parts).filter(|(_, p)| **p == own) {
        via.position = place(via.position);
    }
    for track in board.tracks.iter_mut().filter(|t| t.component == own) {
        track.shape = track.shape.mapped(place, turn, false);
    }
    for graphic in board.graphics.iter_mut().filter(|g| g.component == own) {
        graphic.shape = graphic.shape.mapped(place, turn, false);
    }
    for text in board.texts.iter_mut().filter(|t| t.component == own) {
        text.text.position = place(text.text.position);
        text.text.rotation = normalize_degrees(text.text.rotation + turn);
    }
    for zone in board.zones.iter_mut().filter(|z| z.component == own) {
        let fills = zone.fill.iter_mut();
        let fills = fills.flat_map(|p| std::iter::once(&mut p.outline).chain(&mut p.holes));
        for contour in std::iter::once(&mut zone.outline)
            .chain(&mut zone.holes)
            .chain(fills)
        {
            map_contour(contour, &place);
        }
    }
}
