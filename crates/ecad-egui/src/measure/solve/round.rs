//! Clearances from the middles of what is round: which middle each pair has, and where the number
//! would say nothing.
//!
//! A round edge has a point for its middle. A hole or shaft has an axis, which goes on past the wall
//! only for things that lie along it: the distance is then the same everywhere. Toward anything else
//! an endless axis would meet a lid over the hole or cross another axis in empty air, so there it
//! counts beside its own wall only.

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub};

use super::{Ask, ENDLESS, Gap, is_parallel, told_apart};
use crate::assembly::{FeatureId, Shape};
use crate::measure::{RoundKind, RoundLength, Spot, Subject};

/// How much nearer than its own part an endless axis may come to something, millimetres, before the
/// nearest place counts as one past the end of the wall.
const PAST: f64 = 1e-6;

/// What a subject is measured from here.
#[derive(Clone, Copy, PartialEq)]
enum Middle {
    /// The middle of a round edge.
    Center(FeatureId),
    /// The axis of a hole or shaft.
    Wall(FeatureId),
    /// Itself.
    Own,
}

impl Middle {
    fn subject(self, own: &Subject) -> Subject {
        match self {
            Self::Center(id) => Subject::Spot(id, Spot::Center),
            Self::Wall(id) => Subject::Axis(id),
            Self::Own => *own,
        }
    }
}

impl Ask<'_> {
    /// The clearance of two subjects from the middle or axis of what is round. `None` when nothing is,
    /// and when it would say nothing.
    pub(super) fn round(&mut self, a: &Subject, b: &Subject) -> Option<RoundLength> {
        let (one, two) = (self.middle(a), self.middle(b));
        let subjects = (one.subject(a), two.subject(b));
        let is_axis = |s: &Subject| matches!(s, Subject::Axis(_));
        let kind = match (one, two) {
            (Middle::Own, Middle::Own) => return None,
            (Middle::Center(_), Middle::Center(_)) => RoundKind::CenterToCenter,
            _ if is_axis(&subjects.0) && is_axis(&subjects.1) => RoundKind::AxisToAxis,
            (Middle::Center(_), _) if is_axis(&subjects.1) => RoundKind::AxisToCenter,
            (_, Middle::Center(_)) if is_axis(&subjects.0) => RoundKind::AxisToCenter,
            (Middle::Center(_), Middle::Own) | (Middle::Own, Middle::Center(_)) => {
                RoundKind::ToCenter
            }
            _ => RoundKind::ToAxis,
        };
        let gap = match (one, two) {
            (Middle::Wall(id), Middle::Own) if !is_axis(b) => self.beside(id, b)?,
            (Middle::Own, Middle::Wall(id)) if !is_axis(a) => self.beside(id, a)?.turned(),
            _ => self.between_middles((one, subjects.0), (two, subjects.1))?,
        };
        let numbers = [gap.value, gap.tolerance];
        let mut all = numbers.iter().chain(&gap.from).chain(&gap.to);
        all.all(|v| v.is_finite()).then_some(RoundLength {
            kind,
            value: gap.value,
            method: gap.method,
            tolerance: gap.tolerance,
            from: gap.from,
            to: gap.to,
        })
    }

    fn middle(&mut self, subject: &Subject) -> Middle {
        let Subject::Feature(id) = subject else {
            return Middle::Own;
        };
        match self.features.get(self.scene, *id).map(|f| f.shape) {
            Ok(Shape::Circle { .. }) => Middle::Center(*id),
            Ok(Shape::Cylinder { .. }) => Middle::Wall(*id),
            _ => Middle::Own,
        }
    }

    /// From one middle or axis to another.
    fn between_middles(&mut self, a: (Middle, Subject), b: (Middle, Subject)) -> Option<Gap> {
        let gap = self.clearance(&a.1, &b.1).ok()?;
        let walls = [(a.0, gap.from), (b.0, gap.to)].map(|(middle, foot)| match middle {
            Middle::Wall(id) => Some((id, foot)),
            Middle::Center(_) | Middle::Own => None,
        });
        // A round edge has a direction too, that of the hole it belongs to.
        let along = |(middle, own): (Middle, Subject)| match middle {
            Middle::Center(id) => Subject::Axis(id),
            Middle::Wall(_) | Middle::Own => own,
        };
        if !self.runs_along(&along(a), &along(b)) {
            let mut walls = walls.into_iter().flatten();
            return walls
                .all(|(id, foot)| self.is_at_wall(id, foot))
                .then_some(gap);
        }
        // Parallel axes are as far apart everywhere, so the place is a matter of looks: beside the
        // first wall.
        let shift = match (walls, &a.1, &b.1) {
            (
                [Some((id, foot)), _] | [None, Some((id, foot))],
                Subject::Axis(_),
                Subject::Axis(_),
            ) => {
                let (on, along, (low, high)) = self.wall(id)?;
                let middle = add(on, scaled(along, f64::midpoint(low, high)));
                scaled(along, dot(sub(middle, foot), along))
            }
            _ => [0.0; 3],
        };
        Some(Gap {
            from: add(gap.from, shift),
            to: add(gap.to, shift),
            ..gap
        })
    }

    /// From the axis of a wall to something that has no middle.
    fn beside(&mut self, wall: FeatureId, other: &Subject) -> Option<Gap> {
        let axis = Subject::Axis(wall);
        if matches!(other, Subject::Point(_) | Subject::Spot(..)) {
            let gap = self.clearance(&axis, other).ok()?;
            return self.is_at_wall(wall, gap.from).then_some(gap);
        }
        let gap = self.axis_to_solid(wall, other, ENDLESS).ok()?;
        let shape = match other {
            Subject::Feature(id) => self.features.get(self.scene, *id).ok()?.shape,
            _ => Shape::Freeform,
        };
        // A face or body that the axis goes through is around it or over it, not beside it.
        if gap.touches && !matches!(shape, Shape::Line { .. }) {
            return None;
        }
        if self.runs_along(&axis, other) {
            return Some(gap);
        }
        if matches!(shape, Shape::Plane { .. }) {
            return None;
        }
        let (_, _, reach) = self.wall(wall)?;
        let own = self.axis_to_solid(wall, other, reach).ok()?;
        (own.value <= gap.value + PAST).then_some(own)
    }

    /// Whether a subject lies along an axis, as far as its directions tell.
    fn runs_along(&mut self, axis: &Subject, other: &Subject) -> bool {
        let (Subject::Axis(id), Subject::Feature(with) | Subject::Axis(with)) = (axis, other)
        else {
            return false;
        };
        let Ok((feature, known, tilt)) = self.shape(*with) else {
            return false;
        };
        let Ok((line, own)) = self.axis(*id) else {
            return false;
        };
        let along = line.is.1;
        let sine = if let Shape::Plane { normal, .. } = feature.shape {
            dot(normal, along).abs()
        } else {
            match self.axis(*with) {
                Ok((other, _)) => length(cross(other.is.1, along)),
                Err(_) => return false,
            }
        };
        is_parallel(sine, tilt + own, told_apart(line.method.max(known.method)))
    }

    /// The axis of a wall and from where to where it counts, by the way along it. That is the wall and
    /// its radius more at both ends, since a hole with a chamfer ends below the edges beside it.
    fn wall(&mut self, id: FeatureId) -> Option<(V3, V3, (f64, f64))> {
        let (feature, solid) = (self.solids.feature(self.scene, self.features, id)).ok()?;
        let Shape::Cylinder {
            point,
            axis,
            radius,
        } = feature.shape
        else {
            return None;
        };
        let (low, high) = solid.reach;
        Some((point, axis, (low - radius, high + radius)))
    }

    /// Whether a place of the axis of a wall is where that counts.
    fn is_at_wall(&mut self, id: FeatureId, foot: V3) -> bool {
        self.wall(id).is_some_and(|(on, along, (low, high))| {
            let far = dot(sub(foot, on), along);
            low <= far && far <= high
        })
    }
}
