//! From what someone wants to have done to the changes for it.

use std::collections::{BTreeMap, BTreeSet};

use ecad_model::board::NetId;
use ecad_model::geometry::{BBox, Coord, Point, Shape};
use ecad_model::layer::{Layer, LayerSpan};

use crate::change::LARGEST;
use crate::{Change, ChangeError, ItemId, NetRule, Snapshot};

/// Why a [`Plan`] or a lookup in a [`Snapshot`] fails.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlanError {
    /// The board has no part of this designator or id.
    UnknownPart {
        /// What was asked for.
        name: String,
    },
    /// Several parts have this designator: one of them needs its id.
    SeveralParts {
        /// The designator.
        name: String,
        /// The ids of those that have one.
        ids: Vec<ItemId>,
    },
    /// The part is locked or cannot be moved for another reason.
    FixedPart {
        /// What was asked for.
        name: String,
    },
    /// No part was named.
    NoParts,
    /// A track with less than two points.
    ShortTrack,
    /// Three points of an arc that lie on a line, or an arc without an end.
    StraightArc,
    /// The plan changes nothing.
    Nothing,
    /// A change does not go with the board.
    Change(ChangeError),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPart { name } => write!(f, "the board has no part {name}"),
            Self::SeveralParts { name, .. } => {
                write!(f, "the board has several parts {name}: name one by its id")
            }
            Self::FixedPart { name } => write!(f, "{name} is fixed on the board"),
            Self::NoParts => f.write_str("no part is named"),
            Self::ShortTrack => f.write_str("a track needs two points"),
            Self::StraightArc => f.write_str("the three points of an arc are on a line"),
            Self::Nothing => f.write_str("these changes do nothing"),
            Self::Change(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PlanError {}

impl From<ChangeError> for PlanError {
    fn from(error: ChangeError) -> Self {
        Self::Change(error)
    }
}

impl Snapshot {
    /// The part with this designator, or with this id when several share theirs or have none.
    ///
    /// # Errors
    /// [`PlanError::UnknownPart`] and [`PlanError::SeveralParts`].
    pub fn part(&self, name: &str) -> Result<usize, PlanError> {
        let id = |i: usize| self.ids.components.get(i).and_then(Option::as_deref);
        let parts = self.board.components.iter().enumerate();
        let named = parts.filter(|(_, c)| c.designator == name && !name.is_empty());
        let named: Vec<usize> = named.map(|(i, _)| i).collect();
        if let [only] = named[..] {
            return Ok(only);
        }
        if !named.is_empty() {
            return Err(PlanError::SeveralParts {
                name: name.to_owned(),
                ids: named
                    .into_iter()
                    .filter_map(id)
                    .map(str::to_owned)
                    .collect(),
            });
        }
        (0..self.board.components.len())
            .find(|&i| id(i) == Some(name))
            .ok_or_else(|| PlanError::UnknownPart {
                name: name.to_owned(),
            })
    }

    /// The sizes and distances for the copper of a net, by name. `None` is copper without a net.
    ///
    /// # Errors
    /// When the board has no such net.
    pub fn rule(&self, net: Option<&str>) -> Result<&NetRule, ChangeError> {
        let net = net.map(|name| self.net_named(name)).transpose()?;
        Ok(self.rules.of(&self.board, net))
    }

    fn net_named(&self, name: &str) -> Result<NetId, ChangeError> {
        let net = self.board.net_by_name(name);
        net.ok_or_else(|| ChangeError::UnknownNet {
            net: name.to_owned(),
        })
    }
}

/// What a [`Plan`] comes to.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Planned {
    /// The changes, for [`run`](crate::run) or [`merge()`](crate::merge()).
    pub changes: Vec<Change>,
    /// How many tracks and vias of [unrouted](Plan::unroute) nets stay, since they are locked or part of something
    /// else.
    pub fixed: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Copper {
    Track(usize),
    Via(usize),
}

/// Collects changes of a board step by step. A later step sees what an earlier one did: a part can be moved twice.
///
/// ```
/// use ecad_edit::{BoardIds, Change, Plan, Rules, Snapshot};
/// use ecad_model::board::{Board, Component};
/// use ecad_model::geometry::Point;
///
/// let part = |designator: &str, x| Component {
///     designator: designator.into(),
///     position: Point::from_mm(x, 0.0),
///     ..Component::default()
/// };
/// let board = Board { components: vec![part("R1", 0.0), part("R2", 4.0)], ..Board::default() };
/// let ids = BoardIds { components: vec![Some("a".into()), Some("b".into())], ..BoardIds::default() };
/// let read = Snapshot::new(board, ids, Rules::default());
///
/// // Both parts half a turn about their middle.
/// let mut plan = Plan::new(&read);
/// plan.move_parts(&["R1", "R2"], Point::ZERO, 180.0, None)?;
/// let moved = &plan.finish()?.changes[0];
/// assert!(matches!(moved, Change::MoveComponent { position, .. } if *position == Point::from_mm(4.0, 0.0)));
/// # Ok::<(), ecad_edit::PlanError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Plan<'a> {
    on: &'a Snapshot,
    moves: BTreeMap<usize, (Point, f64)>,
    gone: BTreeSet<Copper>,
    fixed: BTreeSet<Copper>,
    new: Vec<Change>,
}

impl<'a> Plan<'a> {
    /// A plan for a board.
    pub fn new(on: &'a Snapshot) -> Self {
        Self {
            on,
            moves: BTreeMap::new(),
            gone: BTreeSet::new(),
            fixed: BTreeSet::new(),
            new: Vec::new(),
        }
    }

    fn movable(&self, name: &str) -> Result<usize, PlanError> {
        let i = self.on.part(name)?;
        let free = self.on.ids.components.get(i).is_some_and(Option::is_some);
        free.then_some(i).ok_or_else(|| PlanError::FixedPart {
            name: name.to_owned(),
        })
    }

    /// Where a part is after the steps so far.
    fn place_of(&self, part: usize) -> (Point, f64) {
        let component = &self.on.board.components[part];
        let moved = self.moves.get(&part).copied();
        moved.unwrap_or((component.position, component.rotation))
    }

    /// Puts a part, by designator or id, at a place, an angle or both.
    ///
    /// # Errors
    /// When there is no such part, more than one, or it is fixed.
    pub fn place(
        &mut self,
        part: &str,
        at: Option<Point>,
        rotation: Option<f64>,
    ) -> Result<(), PlanError> {
        let i = self.movable(part)?;
        let (was_at, was_turned) = self.place_of(i);
        let place = (at.unwrap_or(was_at), rotation.unwrap_or(was_turned));
        self.moves.insert(i, place);
        Ok(())
    }

    /// Turns parts together by `turn` degrees about a point, and then moves them by `by`. The point is the middle of
    /// the box around their places when `around` is `None`. A part that is named twice moves once.
    ///
    /// # Errors
    /// As in [`Plan::place`], and when no part is named.
    pub fn move_parts(
        &mut self,
        parts: &[impl AsRef<str>],
        by: Point,
        turn: f64,
        around: Option<Point>,
    ) -> Result<(), PlanError> {
        let parts = parts.iter().map(|name| self.movable(name.as_ref()));
        let parts: BTreeSet<usize> = parts.collect::<Result<_, _>>()?;
        if parts.is_empty() {
            return Err(PlanError::NoParts);
        }
        let places = parts.iter().map(|i| self.place_of(*i).0);
        let around = around.unwrap_or_else(|| places.collect::<BBox>().center());
        for i in parts {
            let (at, rotation) = self.place_of(i);
            let place = (at.rotated(around, turn) + by, rotation + turn);
            self.moves.insert(i, place);
        }
        Ok(())
    }

    /// Removes all tracks and vias of a net but those that are fixed, which [`Planned::fixed`] counts.
    ///
    /// # Errors
    /// When there is no such net.
    pub fn unroute(&mut self, net: &str) -> Result<(), PlanError> {
        let net = Some(self.on.net_named(net)?);
        let (board, ids) = (&self.on.board, &self.on.ids);
        let has_id = |ids: &[Option<ItemId>], i: usize| ids.get(i).is_some_and(Option::is_some);
        let tracks = board.tracks.iter().enumerate();
        let tracks = tracks.filter(|(_, t)| t.net == net);
        let tracks = tracks.map(|(i, _)| (Copper::Track(i), has_id(&ids.tracks, i)));
        let vias = board.vias.iter().enumerate();
        let vias = vias.filter(|(_, v)| v.net == net);
        let vias = vias.map(|(i, _)| (Copper::Via(i), has_id(&ids.vias, i)));
        for (item, free) in tracks.chain(vias) {
            let list = if free {
                &mut self.gone
            } else {
                &mut self.fixed
            };
            list.insert(item);
        }
        Ok(())
    }

    /// Removes a track or a via by its id.
    ///
    /// # Errors
    /// When nothing has this id.
    pub fn remove(&mut self, id: &str) -> Result<(), PlanError> {
        let find = |list: &[Option<ItemId>]| list.iter().position(|i| i.as_deref() == Some(id));
        let ids = &self.on.ids;
        let track = find(&ids.tracks).map(Copper::Track);
        let found = track.or_else(|| find(&ids.vias).map(Copper::Via));
        let found = found.ok_or_else(|| ChangeError::UnknownItem { id: id.to_owned() })?;
        self.gone.insert(found);
        Ok(())
    }

    /// Adds straight tracks from point to point. The width is that of the net's rule when `None`.
    ///
    /// # Errors
    /// When there is no such net, or less than two points.
    pub fn track(
        &mut self,
        net: Option<&str>,
        layer: Layer,
        points: &[Point],
        width: Option<Coord>,
    ) -> Result<(), PlanError> {
        let width = width.unwrap_or(self.on.rule(net)?.track_width);
        if points.len() < 2 {
            return Err(PlanError::ShortTrack);
        }
        let ends = points.windows(2).map(|pair| (pair[0], pair[1]));
        let lines = ends.filter(|(start, end)| start != end);
        self.new.extend(lines.map(|(start, end)| Change::AddTrack {
            layer,
            width,
            shape: Shape::Line { start, end },
            net: net.map(str::to_owned),
        }));
        Ok(())
    }

    /// Adds a track that is an arc through three points: its start, any point on it and its end.
    ///
    /// # Errors
    /// When there is no such net, or the points make no arc. One with a radius over 10 m is as good as straight.
    pub fn arc(
        &mut self,
        net: Option<&str>,
        layer: Layer,
        [start, mid, end]: [Point; 3],
        width: Option<Coord>,
    ) -> Result<(), PlanError> {
        let width = width.unwrap_or(self.on.rule(net)?.track_width);
        let shape = Shape::arc_through(start, mid, end);
        let arc = matches!(shape, Shape::Arc { radius, .. } if radius <= LARGEST);
        if start == end || !arc {
            return Err(PlanError::StraightArc);
        }
        self.new.push(Change::AddTrack {
            layer,
            width,
            shape,
            net: net.map(str::to_owned),
        });
        Ok(())
    }

    /// Adds a via. The copper and hole diameters are those of the net's rule when `None`, and the layers may be in
    /// any order.
    ///
    /// # Errors
    /// When there is no such net.
    pub fn via(
        &mut self,
        net: Option<&str>,
        position: Point,
        diameter: Option<Coord>,
        drill: Option<Coord>,
        span: LayerSpan,
    ) -> Result<(), PlanError> {
        let rule = self.on.rule(net)?;
        self.new.push(Change::AddVia {
            position,
            diameter: diameter.unwrap_or(rule.via_diameter),
            drill: drill.unwrap_or(rule.via_drill),
            span: LayerSpan {
                from: span.from.min(span.to),
                to: span.from.max(span.to),
            },
            net: net.map(str::to_owned),
            finish: None,
        });
        Ok(())
    }

    /// The changes: moves, then removals, then new copper.
    ///
    /// # Errors
    /// When there are none, or one does not go with the board.
    pub fn finish(self) -> Result<Planned, PlanError> {
        let ids = &self.on.ids;
        let id = |list: &[Option<ItemId>], i: usize| list.get(i).cloned().flatten();
        let moves = self
            .moves
            .into_iter()
            .filter_map(|(i, (position, rotation))| {
                Some(Change::MoveComponent {
                    id: id(&ids.components, i)?,
                    position,
                    rotation: rotation.rem_euclid(360.0),
                })
            });
        let gone = self.gone.into_iter().filter_map(|item| {
            Some(match item {
                Copper::Track(i) => Change::RemoveTrack {
                    id: id(&ids.tracks, i)?,
                },
                Copper::Via(i) => Change::RemoveVia {
                    id: id(&ids.vias, i)?,
                },
            })
        });
        let changes: Vec<Change> = moves.chain(gone).chain(self.new).collect();
        if changes.is_empty() {
            return Err(PlanError::Nothing);
        }
        self.on.check(&changes)?;
        Ok(Planned {
            changes,
            fixed: self.fixed.len(),
        })
    }
}
