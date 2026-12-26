//! From subjects to values.

mod round;

use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};
use pcb_scene3d::nearest::Soup;

use super::desk::Work;
use super::solid::{DIGITS, Solid, Solids, range, rounding, stretch};
use super::{
    Anchor, BodyId, BodyPart, Detail, Direction, MeasureError, Measurement, Method, Quantity,
    Query, Subject,
};
use crate::assembly::{Certainty, Feature, FeatureId, FeatureKind, Features, Shape};
use crate::scene3d::{CpuMesh, Scene3dData};

/// Sine below which two directions count as parallel, for a corner between them would be anywhere.
const PARALLEL: f64 = 1e-7;
/// The same for a direction that a face or an edge must be square to or run along: corners in single
/// precision do not tell better.
const SQUARE: f64 = 1e-4;

/// A place with what is known of it.
#[derive(Debug, Clone, Copy)]
struct Known<T> {
    is: T,
    method: Method,
    /// Millimetres, or degrees for a direction.
    tolerance: f64,
}

impl<T> Known<T> {
    fn with<U>(&self, is: U) -> Known<U> {
        Known {
            is,
            method: self.method,
            tolerance: self.tolerance,
        }
    }
}

/// An endless line: a point of it and its direction.
type Line = (V3, V3);

/// A point and a direction: along a line, or square to a plane.
#[derive(Debug, Clone, Copy)]
enum Side {
    Line(Line),
    Plane(Line),
}

/// Answers queries, and keeps the geometry it had to work out. Moving instances costs no new work.
#[derive(Default, Clone)]
pub struct Measurer {
    solids: Solids,
    /// How often a value was asked for.
    #[cfg(test)]
    pub(super) asked: usize,
}

impl std::fmt::Debug for Measurer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut f = f.debug_struct("Measurer");
        f.field("solids", &self.solids.len())
            .finish_non_exhaustive()
    }
}

impl Measurer {
    /// Forgets the geometry that `scene` no longer has.
    pub fn retain(&mut self, scene: &Scene3dData) {
        self.solids.retain(scene);
    }

    /// Measures in a scene as it is now. Whether a view shows or hides what is measured does not
    /// count.
    ///
    /// # Errors
    /// Every [`MeasureError`] but [`MeasureError::Off`] and [`MeasureError::Pending`]. There is never a value for a subject that
    /// was replaced or that is not known well enough to say what it is.
    pub fn measure(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        query: &Query,
    ) -> Result<Measurement, MeasureError> {
        self.answer(scene, features, query, &mut Work::default())
    }

    /// The same as far as `work` allows, and [`MeasureError::Pending`] when that is not enough. What was
    /// found until then is kept, and the next call with the same `work` goes on from there.
    pub(super) fn measure_within(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        query: &Query,
        work: &mut Work,
    ) -> Result<Measurement, MeasureError> {
        #[cfg(test)]
        {
            self.asked += 1;
        }
        work.begin();
        // Two that are one thing have no value, whatever they are made of.
        let is_one = matches!(query.subjects.as_slice(), [a, b] if overlap(a, b));
        let direction = match query.quantity {
            Quantity::Along(Direction::Feature(id)) => Some(Subject::Feature(id)),
            _ => None,
        };
        for subject in query.subjects.iter().chain(&direction) {
            // What is wrong with a subject the value says.
            if is_one || !self.solids.prepare(scene, features, subject, work) {
                break;
            }
        }
        let answer = if work.has_run_out() {
            Err(MeasureError::Pending)
        } else {
            self.answer(scene, features, query, work)
        };
        // Where a part of the answer may be missing, it was left out.
        if work.has_run_out() {
            return Err(MeasureError::Pending);
        }
        answer
    }

    fn answer(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        query: &Query,
        work: &mut Work,
    ) -> Result<Measurement, MeasureError> {
        let (least, most) = query.quantity.subjects();
        if !(least..=most).contains(&query.subjects.len()) {
            return Err(MeasureError::Count);
        }
        let mut ask = Ask {
            solids: &mut self.solids,
            scene,
            features,
            work,
        };
        let found = match (query.quantity, query.subjects.as_slice()) {
            (Quantity::Area, faces) => ask.area(faces),
            (Quantity::Radius, [one, ..]) => ask.radius(one),
            (Quantity::Distance, [a, b, ..]) => ask.distance(a, b).map(Found::from),
            (Quantity::Along(direction), [a, b, ..]) => ask.along(direction, a, b).map(Found::from),
            (Quantity::Clearance, [a, b, ..]) => ask.clearance(a, b).map(|gap| {
                let mut found = Found::from(gap);
                if let Detail::Length { touches, round, .. } = &mut found.detail {
                    *touches = gap.touches;
                    *round = ask.round(a, b);
                }
                found
            }),
            (Quantity::Angle, [a, b, ..]) => ask.angle(a, b),
            (_, _) => Err(MeasureError::Count),
        }?;
        self.solids.bound();
        let measurement = Measurement {
            query: query.clone(),
            value: found.value,
            unit: query.quantity.unit(),
            method: found.method,
            tolerance: found.tolerance,
            detail: found.detail,
        };
        let numbers = [measurement.value, measurement.tolerance];
        let places = measurement.witnesses();
        if !(numbers.iter().chain(places.iter().flatten())).all(|v| v.is_finite()) {
            return Err(MeasureError::Range);
        }
        Ok(measurement)
    }

    /// Takes over what another one worked out, as far as `scene` still has it.
    pub(super) fn absorb(&mut self, scene: &Scene3dData, other: Self) {
        self.solids.absorb(other.solids);
        self.solids.retain(scene);
    }

    /// Drops what was not asked for the longest once much is kept, but nothing of the subjects `held`.
    pub(crate) fn trim<'a>(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        held: impl Iterator<Item = &'a Subject> + Clone,
    ) {
        self.solids.trim(scene, features, held);
    }

    /// Whether a quantity can be measured of a subject, whatever the other one is. The triangles of a
    /// body or a face are put in order only for a value.
    ///
    /// # Errors
    /// Those of [`Self::measure`] that come from this subject.
    pub fn accepts(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        quantity: Quantity,
        subject: &Subject,
    ) -> Result<(), MeasureError> {
        let mut ask = Ask {
            solids: &mut self.solids,
            scene,
            features,
            work: &mut Work::default(),
        };
        let accepted = match quantity {
            Quantity::Distance => ask.point(subject).map(|_| ()),
            Quantity::Along(direction) => {
                let (along, ..) = ask.direction(direction)?;
                ask.level(subject, along).map(|_| ())
            }
            Quantity::Clearance => match subject {
                Subject::Axis(id) => ask.has_axis(*id),
                Subject::Body(id) => Solids::meshes(scene, *id).map(|_| ()),
                Subject::Feature(id) => ask.extent(*id).map(|_| ()),
                Subject::Point(_) | Subject::Spot(..) => ask.point(subject).map(|_| ()),
            },
            Quantity::Angle => match subject {
                Subject::Axis(id) => ask.has_axis(*id),
                Subject::Feature(id) => ask.known(*id).map(|_| ()),
                Subject::Point(_) | Subject::Spot(..) | Subject::Body(_) => {
                    Err(MeasureError::Unsupported)
                }
            },
            Quantity::Radius => ask.circle(subject).map(|_| ()),
            Quantity::Area => ask.face(subject).map(|_| ()),
        };
        self.solids.bound();
        accepted
    }

    /// How far a surface may be from the triangles of a face, millimetres.
    pub(crate) fn slack(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        id: FeatureId,
    ) -> Option<f64> {
        let (_, solid) = self.solids.feature(scene, features, id).ok()?;
        Some(solid.grain + solid.chord)
    }

    /// The same for the triangles of a mesh, whose features need not be known.
    pub(crate) fn mesh_slack(
        &mut self,
        scene: &Scene3dData,
        features: &mut Features,
        mesh: &CpuMesh,
    ) -> f64 {
        let (grain, chord) = self.solids.slack(scene, features, mesh);
        grain + chord
    }
}

struct Found {
    value: f64,
    method: Method,
    tolerance: f64,
    detail: Detail,
}

/// A length with its ends, the first one on the first subject.
#[derive(Debug, Clone, Copy)]
struct Gap {
    value: f64,
    from: V3,
    to: V3,
    method: Method,
    tolerance: f64,
    /// Whether it is none as far as is known.
    touches: bool,
}

impl Gap {
    fn new(value: f64, from: V3, to: V3, method: Method, tolerance: f64) -> Self {
        Self {
            value,
            from,
            to,
            method,
            tolerance,
            touches: value <= tolerance,
        }
    }

    fn turned(self) -> Self {
        Self {
            from: self.to,
            to: self.from,
            ..self
        }
    }
}

impl From<Gap> for Found {
    fn from(gap: Gap) -> Self {
        Self {
            value: gap.value,
            method: gap.method,
            tolerance: gap.tolerance,
            detail: Detail::Length {
                from: gap.from,
                to: gap.to,
                touches: false,
                round: None,
            },
        }
    }
}

/// Whether one subject is the other or a part of it.
fn overlap(a: &Subject, b: &Subject) -> bool {
    let within = |body: &BodyId, part: &FeatureId| {
        let of = part.mesh;
        (body.instance, body.revision) == (of.instance, part.revision)
            && body.part.has(of.component)
    };
    match (a, b) {
        (Subject::Body(a), Subject::Body(b)) => {
            (a.instance, a.revision) == (b.instance, b.revision)
                && (a.part == b.part || a.part == BodyPart::Whole || b.part == BodyPart::Whole)
        }
        (Subject::Body(body), Subject::Feature(f) | Subject::Spot(f, _))
        | (Subject::Feature(f) | Subject::Spot(f, _), Subject::Body(body)) => within(body, f),
        // An edge has no distance from its own ends.
        (Subject::Spot(a, _), Subject::Feature(b)) | (Subject::Feature(a), Subject::Spot(b, _)) => {
            a == b
        }
        _ => a == b,
    }
}

/// The nearest points of two endless lines. For parallel ones they are beside the first point.
fn between_lines((p, d): Line, (q, e): Line) -> (V3, V3) {
    let across = cross(d, e);
    let square = dot(across, across);
    let gap = sub(q, p);
    let on = if square < PARALLEL * PARALLEL {
        p
    } else {
        add(p, scaled(d, dot(cross(gap, e), across) / square))
    };
    (on, add(q, scaled(e, dot(sub(on, q), e))))
}

/// The reach of an axis that has no ends.
const ENDLESS: (f64, f64) = (f64::NEG_INFINITY, f64::INFINITY);

/// What a line within `reach` can be nearest to anything in a box with: the part beside the box. It is
/// in pieces, so that the tree of the others need not be searched for the whole of it.
fn stick((on, along): Line, reach: (f64, f64), (low, high): (V3, V3), at: &Transform) -> Soup {
    const PIECES: u32 = 64;
    let corner = |i: usize| [0, 1, 2].map(|k| if i >> k & 1 == 0 { low[k] } else { high[k] });
    let (from, to) = range((0..8).map(|i| dot(sub(at.point(corner(i)), on), along)));
    let [from, to] = [from, to].map(|far| far.max(reach.0).min(reach.1));
    let place = |i: u32| {
        let part = f64::from(i) / f64::from(PIECES);
        add(on, scaled(along, from + (to - from) * part))
    };
    Soup::new((0..PIECES).map(|i| [place(i), place(i + 1), place(i + 1)]))
}

/// How far a line may be off at `p`, when its direction may be by `tilt` degrees.
fn swing((on, along): Line, p: V3, tilt: f64) -> f64 {
    dot(sub(p, on), along).abs() * tilt.to_radians().tan()
}

/// The angle between two directions whichever way they run, degrees.
fn acute(a: V3, b: V3) -> f64 {
    length(cross(a, b)).atan2(dot(a, b).abs()).to_degrees()
}

/// Whether two directions count as parallel that may be off by `tilt` degrees together and whose angle
/// has this sine. `least` is below what no two can be told apart.
fn is_parallel(sine: f64, tilt: f64, least: f64) -> bool {
    sine < least.max(tilt.to_radians().sin())
}

/// The sine from which on two directions that are known this way are told apart: what the host gave is
/// as it says, however little it is off.
fn told_apart(method: Method) -> f64 {
    match method {
        Method::Analytic => PARALLEL,
        Method::Triangles | Method::Fitted => SQUARE,
    }
}

/// `v` without its part along `normal`, with length 1.
fn flat(v: V3, normal: V3) -> Option<V3> {
    let rest = sub(v, scaled(normal, dot(v, normal)));
    unit(rest).filter(|_| length(rest) > 1e-12)
}

struct Ask<'a> {
    solids: &'a mut Solids,
    scene: &'a Scene3dData,
    features: &'a mut Features,
    work: &'a mut Work,
}

impl Ask<'_> {
    fn place(&self, instance: u32) -> Transform {
        self.scene.instance_transform(instance)
    }

    /// A feature of a known shape.
    fn known(&mut self, id: FeatureId) -> Result<Feature, MeasureError> {
        let feature = self.features.get(self.scene, id)?;
        match feature.shape {
            Shape::Ambiguous => Err(MeasureError::Ambiguous),
            Shape::Freeform => Err(MeasureError::Unsupported),
            Shape::Plane { .. }
            | Shape::Cylinder { .. }
            | Shape::Line { .. }
            | Shape::Circle { .. } => Ok(feature),
        }
    }

    /// A feature that has triangles or lines.
    fn extent(&mut self, id: FeatureId) -> Result<Feature, MeasureError> {
        let feature = self.features.get(self.scene, id)?;
        if Solids::has_geometry(self.scene, self.features, &feature) {
            Ok(feature)
        } else {
            Err(MeasureError::NoGeometry)
        }
    }

    fn has_axis(&mut self, id: FeatureId) -> Result<(), MeasureError> {
        match self.known(id)?.shape {
            Shape::Plane { .. } => Err(MeasureError::Unsupported),
            _ => Ok(()),
        }
    }

    /// How well the shape of a feature is known: how, how far it may be off, and by how many degrees
    /// its direction.
    fn shape(&mut self, id: FeatureId) -> Result<(Feature, Known<()>, f64), MeasureError> {
        let feature = self.known(id)?;
        if feature.certainty == Certainty::Exact {
            let known = Known {
                is: (),
                method: Method::Analytic,
                tolerance: DIGITS,
            };
            return Ok((feature, known, DIGITS));
        }
        let (_, solid) = self.solids.feature(self.scene, self.features, id)?;
        let tilt = (2.0 * solid.grain / solid.across.max(solid.grain)).atan();
        let known = Known {
            is: (),
            method: Method::Fitted,
            tolerance: solid.fit,
        };
        Ok((feature, known, tilt.to_degrees()))
    }

    fn anchor(&self, anchor: &Anchor) -> Result<Known<V3>, MeasureError> {
        let revision = self.scene.instance_revision(anchor.instance);
        if revision.ok_or(MeasureError::UnknownInstance)? != anchor.revision {
            return Err(MeasureError::Stale);
        }
        let numbers = anchor.at.iter().chain([&anchor.tolerance]);
        if !numbers.into_iter().all(|v| v.is_finite()) || anchor.tolerance < 0.0 {
            return Err(MeasureError::Range);
        }
        let place = self.place(anchor.instance);
        let is_known = anchor.tolerance == 0.0;
        Ok(Known {
            is: place.point(anchor.at),
            method: if is_known {
                Method::Analytic
            } else {
                Method::Triangles
            },
            tolerance: DIGITS + anchor.tolerance * stretch(&place),
        })
    }

    /// The point that a subject is, if it is one.
    fn point(&mut self, subject: &Subject) -> Result<Known<V3>, MeasureError> {
        match subject {
            Subject::Point(anchor) => self.anchor(anchor),
            Subject::Spot(id, spot) => {
                let (feature, known, _) = self.shape(*id)?;
                let at = spot.of(&feature.shape).ok_or(MeasureError::Unsupported)?;
                let mut point = known.with(at);
                // The end of an edge is a corner of the mesh, not a fit.
                if point.method == Method::Fitted && matches!(feature.shape, Shape::Line { .. }) {
                    point.method = Method::Triangles;
                }
                Ok(point)
            }
            Subject::Feature(_) | Subject::Axis(_) | Subject::Body(_) => {
                Err(MeasureError::Unsupported)
            }
        }
    }

    /// The endless line along or through a feature.
    fn axis(&mut self, id: FeatureId) -> Result<(Known<Line>, f64), MeasureError> {
        let (feature, known, tilt) = self.shape(id)?;
        let line = match feature.shape {
            Shape::Line { from, to } => {
                let along = unit(sub(to, from)).ok_or(MeasureError::Range)?;
                (scaled(add(from, to), 0.5), along)
            }
            Shape::Circle { center, axis, .. } => (center, axis),
            Shape::Cylinder { point, axis, .. } => (point, axis),
            Shape::Plane { .. } | Shape::Freeform | Shape::Ambiguous => {
                return Err(MeasureError::Unsupported);
            }
        };
        Ok((known.with(line), tilt))
    }

    fn solid(&mut self, subject: &Subject) -> Result<(Arc<Solid>, Known<Transform>), MeasureError> {
        let given = |at: V3, known: &Known<V3>| {
            let solid = Solid {
                soup: Soup::new([[at; 3]]),
                grain: known.tolerance.min(DIGITS + rounding([&at])),
                ..Solid::default()
            };
            (Arc::new(solid), known.with(Transform::IDENTITY))
        };
        match subject {
            Subject::Point(_) | Subject::Spot(..) => {
                let point = self.point(subject)?;
                Ok(given(point.is, &point))
            }
            Subject::Feature(id) => {
                let (feature, solid) = self.solids.feature(self.scene, self.features, *id)?;
                let is_line = matches!(feature.shape, Shape::Line { .. });
                let method = if is_line && feature.certainty == Certainty::Exact {
                    Method::Analytic
                } else {
                    Method::Triangles
                };
                let known = Known {
                    is: self.place(id.mesh.instance),
                    method,
                    tolerance: solid.grain + solid.chord,
                };
                Ok((solid, known))
            }
            Subject::Body(id) => {
                let solid = self.solids.body(self.scene, self.features, *id)?;
                let place = self.place(id.instance);
                let known = Known {
                    is: place,
                    method: Method::Triangles,
                    tolerance: (solid.grain + solid.chord) * stretch(&place),
                };
                Ok((solid, known))
            }
            Subject::Axis(_) => Err(MeasureError::Unsupported),
        }
    }

    fn distance(&mut self, a: &Subject, b: &Subject) -> Result<Gap, MeasureError> {
        let (p, q) = (self.point(a)?, self.point(b)?);
        if overlap(a, b) {
            return Err(MeasureError::Same);
        }
        Ok(Gap::new(
            length(sub(q.is, p.is)),
            p.is,
            q.is,
            p.method.max(q.method),
            p.tolerance + q.tolerance,
        ))
    }

    fn clearance(&mut self, a: &Subject, b: &Subject) -> Result<Gap, MeasureError> {
        if overlap(a, b) {
            return Err(MeasureError::Same);
        }
        let is_axis = |s: &Subject| matches!(s, Subject::Axis(_));
        let has_extent = |s: &Subject| matches!(s, Subject::Feature(_) | Subject::Body(_));
        match (a, b) {
            (Subject::Axis(id), other) if has_extent(other) => {
                return self.axis_to_solid(*id, other, ENDLESS);
            }
            (other, Subject::Axis(id)) if has_extent(other) => {
                return self.axis_to_solid(*id, other, ENDLESS).map(Gap::turned);
            }
            _ if is_axis(a) || is_axis(b) => return self.axis_clearance(a, b),
            _ => {}
        }
        let ((solid_a, at_a), (solid_b, at_b)) = (self.solid(a)?, self.solid(b)?);
        let found = self.work.nearest(
            (&solid_a.soup, at_a.is.matrix()),
            (&solid_b.soup, at_b.is.matrix()),
        )?;
        let mut between = Gap::new(
            found.distance,
            found.a,
            found.b,
            at_a.method.max(at_b.method),
            at_a.tolerance + at_b.tolerance,
        );
        // Where the two are nearest there may be no curve near.
        let grain = solid_a.grain * stretch(&at_a.is) + solid_b.grain * stretch(&at_b.is);
        between.touches = found.distance <= grain;
        Ok(between)
    }

    /// From an axis to a face, an edge or a body. The axis is used from its point on as far as `reach`
    /// says to both sides.
    fn axis_to_solid(
        &mut self,
        id: FeatureId,
        other: &Subject,
        reach: (f64, f64),
    ) -> Result<Gap, MeasureError> {
        let (line, tilt) = self.axis(id)?;
        let (solid, at) = self.solid(other)?;
        let bounds = solid.soup.bounds().ok_or(MeasureError::NoGeometry)?;
        let axis = stick(line.is, reach, bounds, &at.is);
        let found = self.work.nearest(
            (&axis, Transform::IDENTITY.matrix()),
            (&solid.soup, at.is.matrix()),
        )?;
        let tolerance = line.tolerance + at.tolerance + swing(line.is, found.a, tilt);
        let method = line.method.max(at.method);
        Ok(Gap::new(
            found.distance,
            found.a,
            found.b,
            method,
            tolerance,
        ))
    }

    /// From an endless line to a point or to another one.
    fn axis_clearance(&mut self, a: &Subject, b: &Subject) -> Result<Gap, MeasureError> {
        let (p, q, method, tolerance) = match (a, b) {
            (Subject::Axis(a), Subject::Axis(b)) => {
                let ((one, tilt), (two, other)) = (self.axis(*a)?, self.axis(*b)?);
                let method = one.method.max(two.method);
                let sine = length(cross(one.is.1, two.is.1));
                let (p, q) = if is_parallel(sine, tilt + other, told_apart(method)) {
                    // Where nearly parallel lines meet says nothing about the two holes.
                    let (on, along) = one.is;
                    (
                        on,
                        add(two.is.0, scaled(along, dot(sub(on, two.is.0), along))),
                    )
                } else {
                    between_lines(one.is, two.is)
                };
                let tolerance = one.tolerance
                    + two.tolerance
                    + swing(one.is, p, tilt)
                    + swing(two.is, q, other);
                (p, q, method, tolerance)
            }
            (Subject::Axis(id), point) | (point, Subject::Axis(id)) => {
                let (line, tilt) = self.axis(*id)?;
                let point = self.point(point)?;
                let (on, along) = line.is;
                let far = dot(sub(point.is, on), along);
                let foot = add(on, scaled(along, far));
                let tolerance = line.tolerance + point.tolerance + swing(line.is, foot, tilt);
                let method = line.method.max(point.method);
                if matches!(a, Subject::Axis(_)) {
                    (foot, point.is, method, tolerance)
                } else {
                    (point.is, foot, method, tolerance)
                }
            }
            _ => return Err(MeasureError::Unsupported),
        };
        Ok(Gap::new(length(sub(q, p)), p, q, method, tolerance))
    }

    /// The one place that a subject has along a direction, if it has one.
    fn level(&mut self, subject: &Subject, along: V3) -> Result<Known<V3>, MeasureError> {
        let id = match subject {
            Subject::Point(_) | Subject::Spot(..) => return self.point(subject),
            Subject::Body(_) => return Err(MeasureError::Unsupported),
            Subject::Feature(id) | Subject::Axis(id) => *id,
        };
        let (feature, known, tilt) = self.shape(id)?;
        let is_line = matches!(subject, Subject::Axis(_));
        let is_square = |v: V3| dot(v, along).abs() < SQUARE.max(tilt.to_radians().sin());
        let is_along = |v: V3| length(cross(v, along)) < SQUARE.max(tilt.to_radians().sin());
        let at = match feature.shape {
            Shape::Plane { point, normal } if is_along(normal) => point,
            Shape::Line { from, to } if is_square(unit(sub(to, from)).unwrap_or(along)) => {
                scaled(add(from, to), 0.5)
            }
            Shape::Circle { center, axis, .. } if !is_line && is_along(axis) => center,
            Shape::Circle { center, axis, .. } if is_line && is_square(axis) => center,
            Shape::Cylinder { point, axis, .. } if is_line && is_square(axis) => point,
            // It is at many places along this direction.
            _ => return Err(MeasureError::Unsupported),
        };
        Ok(known.with(at))
    }

    /// A direction of length 1, how it is known, and by how many degrees it may be off.
    fn direction(&mut self, direction: Direction) -> Result<(V3, Method, f64), MeasureError> {
        match direction {
            Direction::Scene(v) => {
                let v = unit(v).filter(|v| v.iter().all(|c| c.is_finite()));
                Ok((v.ok_or(MeasureError::Range)?, Method::Analytic, 0.0))
            }
            Direction::Feature(id) => {
                let (feature, known, tilt) = self.shape(id)?;
                let along = if let Shape::Plane { normal, .. } = feature.shape {
                    normal
                } else {
                    self.axis(id)?.0.is.1
                };
                Ok((along, known.method, tilt))
            }
        }
    }

    fn along(
        &mut self,
        direction: Direction,
        a: &Subject,
        b: &Subject,
    ) -> Result<Gap, MeasureError> {
        if overlap(a, b) {
            return Err(MeasureError::Same);
        }
        let (along, method, tilt) = self.direction(direction)?;
        let (p, q) = (self.level(a, along)?, self.level(b, along)?);
        let gap = sub(q.is, p.is);
        let far = dot(gap, along);
        let end = add(p.is, scaled(along, far));
        let beside = length(sub(gap, scaled(along, far)));
        let swing = beside * tilt.to_radians().tan();
        Ok(Gap::new(
            far.abs(),
            p.is,
            end,
            method.max(p.method).max(q.method),
            p.tolerance + q.tolerance + swing,
        ))
    }

    /// What an angle can be measured from.
    fn side(&mut self, subject: &Subject) -> Result<(Side, Method, f64), MeasureError> {
        let (Subject::Feature(id) | Subject::Axis(id)) = subject else {
            return Err(MeasureError::Unsupported);
        };
        let (feature, known, tilt) = self.shape(*id)?;
        let side = match (feature.shape, subject) {
            (Shape::Plane { point, normal }, Subject::Feature(_)) => Side::Plane((point, normal)),
            _ => Side::Line(self.axis(*id)?.0.is),
        };
        Ok((side, known.method, tilt))
    }

    fn angle(&mut self, a: &Subject, b: &Subject) -> Result<Found, MeasureError> {
        if overlap(a, b) {
            return Err(MeasureError::Same);
        }
        let ((one, method, tilt), (two, other_method, other_tilt)) = (self.side(a)?, self.side(b)?);
        let (value, witnesses) = match (one, two) {
            (Side::Line(a), Side::Line(b)) => {
                let (p, q) = between_lines(a, b);
                let corner = scaled(add(p, q), 0.5);
                let b_way = if dot(a.1, b.1) < 0.0 { -1.0 } else { 1.0 };
                // Toward the picked edges where that is one way for both.
                let turned = if dot(sub(a.0, p), a.1) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                let ends = [scaled(a.1, turned), scaled(b.1, turned * b_way)];
                (acute(a.1, b.1), (corner, ends, a.0, b.0))
            }
            (Side::Plane(a), Side::Plane(b)) => {
                let ridge = unit(cross(a.1, b.1)).unwrap_or(a.1);
                let middle = scaled(add(a.0, b.0), 0.5);
                let corner = meet(middle, a, b);
                let toward = |(at, normal): Line| {
                    let way = cross(ridge, normal);
                    if dot(sub(at, corner), way) < 0.0 {
                        scaled(way, -1.0)
                    } else {
                        way
                    }
                };
                let (u, v) = (toward(a), toward(b));
                let v = if dot(u, v) < 0.0 { scaled(v, -1.0) } else { v };
                (acute(a.1, b.1), (corner, [u, v], a.0, b.0))
            }
            (Side::Line(line), Side::Plane(plane)) | (Side::Plane(plane), Side::Line(line)) => {
                let is_first = matches!(one, Side::Line(_));
                let fall = dot(line.1, plane.1);
                let far = dot(sub(plane.0, line.0), plane.1) / fall;
                let corner = add(line.0, scaled(line.1, far));
                let up = if far > 0.0 { -1.0 } else { 1.0 };
                let along = scaled(line.1, up);
                // A line square to the plane is so against every line in it.
                let shadow = flat(along, plane.1)
                    .or_else(|| flat(sub(plane.0, corner), plane.1))
                    .or_else(|| flat([1.0, 0.0, 0.0], plane.1))
                    .or_else(|| flat([0.0, 1.0, 0.0], plane.1))
                    .unwrap_or_default();
                let ends = if is_first {
                    [along, shadow]
                } else {
                    [shadow, along]
                };
                let (first, second) = if is_first {
                    (line.0, plane.0)
                } else {
                    (plane.0, line.0)
                };
                let value = 90.0 - acute(line.1, plane.1);
                (value, (corner, ends, first, second))
            }
        };
        let (corner, ends, first, second) = witnesses;
        let tolerance = tilt + other_tilt;
        // A corner that only the rounding of the two makes would be kilometres away.
        let is_parallel = is_parallel(value.to_radians().sin(), tolerance, PARALLEL);
        let detail = if is_parallel || !corner.iter().all(|v| v.is_finite()) {
            Detail::Angle {
                from: first,
                corner: None,
                to: second,
            }
        } else {
            // As far from the corner as the picks are, so that the arc is where they are.
            let reach = [first, second].map(|p| length(sub(p, corner)));
            let reach = reach.into_iter().fold(f64::INFINITY, f64::min).max(1.0);
            let end = |way: V3| add(corner, scaled(way, reach));
            Detail::Angle {
                from: end(ends[0]),
                corner: Some(corner),
                to: end(ends[1]),
            }
        };
        Ok(Found {
            value,
            method: method.max(other_method),
            tolerance,
            detail,
        })
    }

    /// A face, by a subject that is one.
    fn face(&mut self, subject: &Subject) -> Result<FeatureId, MeasureError> {
        let Subject::Feature(id) = subject else {
            return Err(MeasureError::Unsupported);
        };
        let feature = self.extent(*id)?;
        match feature.kind {
            FeatureKind::Face => Ok(*id),
            FeatureKind::Edge => Err(MeasureError::Unsupported),
        }
    }

    /// The middle, the axis and the radius of a round edge or wall.
    fn circle(&mut self, subject: &Subject) -> Result<(FeatureId, Line, f64), MeasureError> {
        let Subject::Feature(id) = subject else {
            return Err(MeasureError::Unsupported);
        };
        match self.known(*id)?.shape {
            Shape::Circle {
                center,
                axis,
                radius,
            }
            | Shape::Cylinder {
                point: center,
                axis,
                radius,
            } => Ok((*id, (center, axis), radius)),
            Shape::Plane { .. } | Shape::Line { .. } | Shape::Freeform | Shape::Ambiguous => {
                Err(MeasureError::Unsupported)
            }
        }
    }

    fn radius(&mut self, subject: &Subject) -> Result<Found, MeasureError> {
        let (id, (center, axis), radius) = self.circle(subject)?;
        let (_, known, _) = self.shape(id)?;
        // Toward a place that the rim has: an arc is not everywhere.
        let solid = self.solids.feature(self.scene, self.features, id);
        let toward = solid.ok().and_then(|(_, solid)| {
            let place = self.place(id.mesh.instance);
            flat(sub(place.point(solid.middle), center), axis)
        });
        let way = toward
            .or_else(|| flat([1.0, 0.0, 0.0], axis))
            .or_else(|| flat([0.0, 1.0, 0.0], axis))
            .ok_or(MeasureError::Range)?;
        Ok(Found {
            value: radius,
            method: known.method,
            tolerance: known.tolerance,
            detail: Detail::Radius {
                center,
                rim: add(center, scaled(way, radius)),
            },
        })
    }

    fn area(&mut self, faces: &[Subject]) -> Result<Found, MeasureError> {
        let (mut value, mut tolerance, mut places) = (0.0, 0.0, Vec::new());
        for (i, subject) in faces.iter().enumerate() {
            let id = self.face(subject)?;
            if faces[..i].contains(subject) {
                return Err(MeasureError::Same);
            }
            let (_, solid) = self.solids.feature(self.scene, self.features, id)?;
            value += solid.area;
            tolerance += solid.area_slack;
            places.push(self.place(id.mesh.instance).point(solid.middle));
        }
        Ok(Found {
            value,
            method: Method::Triangles,
            tolerance,
            detail: Detail::Area { places },
        })
    }
}

/// The point of the line in which two planes meet that is nearest to `p`.
fn meet(p: V3, (a, n): Line, (b, m): Line) -> V3 {
    let (to_a, to_b, c) = (dot(sub(a, p), n), dot(sub(b, p), m), dot(n, m));
    let det = 1.0 - c * c;
    let (x, y) = ((to_a - c * to_b) / det, (to_b - c * to_a) / det);
    add(p, add(scaled(n, x), scaled(m, y)))
}
