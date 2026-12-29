//! What is inside a finished hole: its room, the copper of its caps, what fills it and what stays open.
//!
//! Protection and mass read it from here, so that they agree on every hole.

use super::back_drills::Part;
use super::holes::{Bore, Opening};
use super::{Measurements, Provenance};
use crate::board::ViaProtection;

/// The inside of a finished hole. A back drilled one is what is left of its barrel, and a back drill the wider opening.
///
/// A cap lies inside the hole, flush with the outer face of the copper, so it takes its thickness from the depth.
pub(super) struct Inside {
    /// Where it is. `None` when its layers are unknown.
    pub part: Option<Part>,
    /// The finished opening.
    pub opening: Option<Opening>,
    /// From end to end, millimetres.
    pub depth: Option<f64>,
    /// How the depth is known. `Unavailable` without one.
    pub depth_provenance: Provenance,
    /// Whether a cap closes the upper and the lower end. `None` when back drills cut an unknown end.
    pub caps: Option<[bool; 2]>,
    /// How thick a cap is, millimetres.
    cap: Option<f64>,
    protection: ViaProtection,
}

impl Inside {
    /// The room before anything is in it, cubic millimetres.
    pub fn capacity(&self) -> Option<f64> {
        self.room(self.depth?)
    }

    /// The room over a part of the depth. Where nothing is left of the barrel its size does not matter.
    fn room(&self, depth: f64) -> Option<f64> {
        if self.depth == Some(0.0) {
            return Some(0.0);
        }
        Some(self.opening?.area() * depth)
    }

    /// The openings that caps close, square millimetres.
    pub fn cap_area(&self) -> Option<f64> {
        match self.ends()? {
            0.0 => Some(0.0),
            ends => Some(self.opening?.area() * ends),
        }
    }

    /// The copper of the caps, cubic millimetres. `None` too when the hole is not deep enough for them.
    pub fn cap_volume(&self) -> Option<f64> {
        let area = self.cap_area()?;
        if area == 0.0 {
            return Some(0.0);
        }
        let is_too_thick = self
            .depth
            .is_some_and(|depth| self.filled_between([0.0, depth]).is_none());
        self.cap.filter(|_| !is_too_thick).map(|cap| area * cap)
    }

    /// How many ends have a cap.
    fn ends(&self) -> Option<f64> {
        let ends = self.caps?.into_iter().filter(|c| *c);
        Some(ends.count() as f64)
    }

    /// The heights between which a hole with these ends is filled. `None` when the thickness of a cap is unknown or the
    /// caps leave no room.
    pub fn filled_between(&self, [low, high]: [f64; 2]) -> Option<[f64; 2]> {
        let caps = self.caps?;
        let thickness = |is_there: bool| if is_there { self.cap } else { Some(0.0) };
        let filled = [low + thickness(caps[1])?, high - thickness(caps[0])?];
        (filled[0] <= filled[1]).then_some(filled)
    }

    /// The fill of a filled hole, cubic millimetres. It is what the caps leave of the room.
    pub fn fill(&self) -> Option<f64> {
        let [low, high] = self.filled_between([0.0, self.depth?])?;
        self.room(high - low)
    }

    /// What stays open, cubic millimetres: nothing in a filled hole, and the room between the caps in another one. A plug
    /// has no known depth, and so leaves an unknown room.
    pub fn residual(&self) -> Option<f64> {
        if self.protection.filled {
            return Some(0.0);
        }
        let is_plugged = self.protection.plugged.contains(&true);
        self.fill().filter(|_| !is_plugged)
    }
}

impl Measurements<'_> {
    /// What is inside a finished hole.
    pub(super) fn inside(&self, bore: &Bore) -> Inside {
        let protection = bore.protection;
        let span = self.hole_span(bore);
        let drilled = self.back_drilled();
        // What a back drill takes and leaves is concluded from its layers.
        let known = || Provenance::Inferred.and(self.span_provenance(bore));
        let (part, depth, cut) = if let Some(hole) = drilled.hole(bore) {
            let figures = &hole.figures;
            let depth = figures.barrel_mm.map(|d| (d, figures.depth_basis));
            (figures.barrel.map(Part::from), depth, hole.cut)
        } else if let Some(drill) = drilled.drill(bore) {
            let depth = drill
                .depth
                .map(|d| (d, known().and(self.plating_provenance(bore))));
            (drill.part, depth, Some([false; 2]))
        } else {
            (
                span.map(Part::from),
                self.hole_depth(bore),
                Some([false; 2]),
            )
        };
        let cap = self.source.plating.cap.filter(|&t| t > 0);
        Inside {
            part,
            opening: self.finished(bore),
            depth: depth.map(|d| d.0),
            depth_provenance: depth.map_or(Provenance::Unavailable, |d| d.1),
            caps: if protection.capped {
                cut.map(|cut| cut.map(|is_cut| !is_cut))
            } else {
                Some([false; 2])
            },
            cap: cap.map(|t| t as f64 / 1e6),
            protection,
        }
    }
}
