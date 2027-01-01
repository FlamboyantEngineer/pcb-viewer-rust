//! The kinds of curves and surfaces a STEP face is made of, on the geometry of `truck-geometry`.
//!
//! # Source
//!
//! Stands in place of `truck-stepio` 0.3.0 (Apache-2.0, see THIRD-PARTY.md): the types follow
//! `src/in/alias.rs` 17-33, 114-118, 140-147, 167-173, 192-195 and 213-218, and [`Sphere`] lines 234
//! and 241-318. Curves in the plane of a surface are left out, since an edge is cut by its
//! curve in space.

use std::f64::consts::{PI, TAU};
use std::ops::Bound;

use truck_geometry::prelude::*;
use truck_geotrait::{
    BoundedCurve, Invertible, ParameterDivision1D, ParameterDivision2D, ParametricCurve,
    ParametricSurface3D, SearchNearestParameterD1, SearchNearestParameterD2, SearchParameterD1,
    SearchParameterD2,
};
use truck_meshalgo::prelude::PolylineCurve;

/// A line turned about Z, which it meets in the tip, put in its place.
pub(super) type Cone = Processor<RevolutedCurve<Line<Point3>>, Matrix4>;

/// Part of a unit conic, put in its place.
pub(super) type Placed<C> = Processor<TrimmedCurve<C>, Matrix4>;

#[derive(
    Clone,
    Copy,
    Debug,
    ParametricCurve,
    BoundedCurve,
    Invertible,
    ParameterDivision1D,
    SearchParameterD1,
    SearchNearestParameterD1,
)]
pub(super) enum Conic {
    /// Circles too.
    Ellipse(Placed<UnitCircle<Point3>>),
    Hyperbola(Placed<UnitHyperbola<Point3>>),
    Parabola(Placed<UnitParabola<Point3>>),
}

#[derive(
    Clone,
    Debug,
    ParametricCurve,
    BoundedCurve,
    Invertible,
    ParameterDivision1D,
    SearchParameterD1,
    SearchNearestParameterD1,
)]
pub(super) enum Curve {
    Line(Line<Point3>),
    Polyline(PolylineCurve<Point3>),
    Conic(Conic),
    BSplineCurve(BSplineCurve<Point3>),
    NurbsCurve(NurbsCurve<Vector4>),
}

#[derive(
    Clone,
    Copy,
    Debug,
    ParametricSurface3D,
    ParameterDivision2D,
    SearchParameterD2,
    SearchNearestParameterD2,
    Invertible,
)]
pub(super) enum ElementarySurface {
    Plane(Plane),
    Sphere(Processor<Sphere, Matrix4>),
    Cylinder(Processor<RevolutedCurve<Line<Point3>>, Matrix4>),
    Torus(Processor<Torus, Matrix4>),
    Cone(Cone),
}

#[derive(
    Clone,
    Debug,
    ParametricSurface3D,
    ParameterDivision2D,
    SearchParameterD2,
    SearchNearestParameterD2,
    Invertible,
)]
pub(super) enum SweptCurve {
    Extruded(ExtrudedCurve<Curve, Vector3>),
    Revolved(Processor<RevolutedCurve<Curve>, Matrix4>),
}

#[derive(
    Clone,
    Debug,
    ParametricSurface3D,
    ParameterDivision2D,
    SearchParameterD2,
    SearchNearestParameterD2,
    Invertible,
)]
pub(super) enum StepSurface {
    ElementarySurface(Box<ElementarySurface>),
    SweptCurve(Box<SweptCurve>),
    BSplineSurface(Box<BSplineSurface<Point3>>),
    NurbsSurface(Box<NurbsSurface<Vector4>>),
}

/// A sphere with the parameters of a `SPHERICAL_SURFACE`: longitude, then latitude from the
/// equator. The geometry library's own has the angle from the pole, then longitude.
#[derive(Clone, Copy, Debug)]
pub(super) struct Sphere(pub truck_geometry::prelude::Sphere);

impl ParametricSurface for Sphere {
    type Point = Point3;
    type Vector = Vector3;
    fn subs(&self, u: f64, v: f64) -> Point3 {
        self.0.subs(PI / 2.0 - v, u)
    }
    fn uder(&self, u: f64, v: f64) -> Vector3 {
        self.0.vder(PI / 2.0 - v, u)
    }
    fn vder(&self, u: f64, v: f64) -> Vector3 {
        -self.0.uder(PI / 2.0 - v, u)
    }
    fn uuder(&self, u: f64, v: f64) -> Vector3 {
        self.0.vvder(PI / 2.0 - v, u)
    }
    fn uvder(&self, u: f64, v: f64) -> Vector3 {
        -self.0.uvder(PI / 2.0 - v, u)
    }
    fn vvder(&self, u: f64, v: f64) -> Vector3 {
        self.0.uuder(PI / 2.0 - v, u)
    }
    fn parameter_range(&self) -> (ParameterRange, ParameterRange) {
        (
            (Bound::Included(0.0), Bound::Excluded(TAU)),
            (Bound::Included(-PI / 2.0), Bound::Excluded(PI / 2.0)),
        )
    }
    fn u_period(&self) -> Option<f64> {
        Some(TAU)
    }
}

impl ParametricSurface3D for Sphere {
    fn normal(&self, u: f64, v: f64) -> Vector3 {
        self.0.normal(PI / 2.0 - v, u)
    }
}

impl SearchNearestParameter<D2> for Sphere {
    type Point = Point3;
    /// Worked out here, since the geometry library gives no number at a pole.
    fn search_nearest_parameter<H: Into<SPHint2D>>(
        &self,
        point: Point3,
        hint: H,
        _: usize,
    ) -> Option<(f64, f64)> {
        let out = (point - self.0.center()).normalize();
        let latitude = out.z.clamp(-1.0, 1.0).asin();
        let around = match hint.into() {
            SPHint2D::Parameter(around, _) if out.x.hypot(out.y).so_small() => around,
            _ => out.y.atan2(out.x).rem_euclid(TAU),
        };
        out.is_finite().then_some((around, latitude))
    }
}

impl SearchParameter<D2> for Sphere {
    type Point = Point3;
    fn search_parameter<H: Into<SPHint2D>>(
        &self,
        point: Point3,
        hint: H,
        trials: usize,
    ) -> Option<(f64, f64)> {
        // At a pole the longitude is that of the hint.
        let hint = match hint.into() {
            SPHint2D::Parameter(around, latitude) => {
                SPHint2D::Parameter(PI / 2.0 - latitude, around)
            }
            _ => SPHint2D::None,
        };
        let (from_pole, around) = self.0.search_parameter(point, hint, trials)?;
        Some((around, PI / 2.0 - from_pole))
    }
}

impl ParameterDivision2D for Sphere {
    fn parameter_division(
        &self,
        (around, (low, high)): ((f64, f64), (f64, f64)),
        tol: f64,
    ) -> (Vec<f64>, Vec<f64>) {
        let from_pole = (PI / 2.0 - high, PI / 2.0 - low);
        let (rows, around) = self.0.parameter_division((from_pole, around), tol);
        (around, rows.into_iter().map(|u| PI / 2.0 - u).collect())
    }
}
