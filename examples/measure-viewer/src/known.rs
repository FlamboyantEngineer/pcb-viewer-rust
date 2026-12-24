//! What the bench has to measure, by calls alone.

use std::fmt::Write as _;

use ecad_egui::assembly::{Features, LengthUnit, Shape};
use ecad_egui::measure::{BodyId, Direction, MeasureError, Measurer, Quantity, Query, Subject};
use ecad_egui::scene3d::Scene3dData;
use ecad_field::geometry::V3;

use crate::parts::{BALL, BLOCKS, HOLE, NUT, OBLIQUE, PLATE, ROUND, SIDE, SIZE, TIPPED, bench};

/// A query with the answer it must have.
#[derive(Debug, Clone)]
pub struct Known {
    /// What it is.
    pub name: &'static str,
    /// The question.
    pub query: Query,
    /// The value the parts were made with, or why there is none.
    pub answer: Result<f64, MeasureError>,
}

/// Finds a face or an edge by its shape.
fn find(
    scene: &Scene3dData,
    features: &mut Features,
    instance: u32,
    fits: impl Fn(&Shape) -> bool,
) -> Result<Subject, MeasureError> {
    let all = features.all(scene, instance)?;
    let found = all.iter().find(|f| fits(&f.shape));
    found
        .map(|f| Subject::Feature(f.id))
        .ok_or(MeasureError::UnknownFeature)
}

fn faces(way: V3) -> impl Fn(&Shape) -> bool {
    move |shape| {
        matches!(shape, Shape::Plane { normal, .. }
            if normal.iter().zip(way).all(|(a, b)| (a - b).abs() < 1e-4))
    }
}

/// The queries for a [bench](bench()).
///
/// # Errors
/// [`MeasureError`] when the scene is another one.
pub fn known(scene: &Scene3dData, features: &mut Features) -> Result<Vec<Known>, MeasureError> {
    let body = |instance| {
        let id = BodyId::instance(scene, instance);
        id.map(Subject::Body).ok_or(MeasureError::UnknownInstance)
    };
    let [a, b] = BLOCKS;
    let right = find(scene, features, a, faces([1.0, 0.0, 0.0]))?;
    let left = find(scene, features, b, faces([-1.0, 0.0, 0.0]))?;
    let top = find(scene, features, a, faces([0.0, 0.0, 1.0]))?;
    let plate = find(scene, features, PLATE, faces([0.0, 0.0, 1.0]))?;
    let hole = find(scene, features, PLATE, |s| {
        matches!(s, Shape::Cylinder { .. })
    })?;
    let side = find(scene, features, NUT, |s| *s == Shape::Ambiguous)?;
    let disc = std::f64::consts::PI * (HOLE / 2.0).powi(2);
    // From the side of the block at y = 5 to the ball around y = 20, both at some equal height.
    let ball = 20.0 - ROUND - SIDE / 2.0;
    let of = |name, quantity, subjects: &[Subject], answer| Known {
        name,
        query: Query::new(quantity, subjects.iter().copied()),
        answer,
    };
    Ok(vec![
        of(
            "gap of two faces",
            Quantity::Clearance,
            &[right, left],
            Ok(SIDE),
        ),
        of(
            "the same along X",
            Quantity::Along(Direction::X),
            &[right, left],
            Ok(SIDE),
        ),
        of(
            "radius of the hole",
            Quantity::Radius,
            &[hole],
            Ok(HOLE / 2.0),
        ),
        of(
            "corner of a block",
            Quantity::Angle,
            &[right, top],
            Ok(90.0),
        ),
        of("side of a block", Quantity::Area, &[right], Ok(SIDE * SIDE)),
        of(
            "plate with its hole",
            Quantity::Area,
            &[plate],
            Ok(SIZE[0] * SIZE[1] - disc),
        ),
        of(
            "oblique clearance",
            Quantity::Clearance,
            &[body(a)?, body(TIPPED)?],
            Ok(OBLIQUE),
        ),
        of(
            "ball of triangles",
            Quantity::Clearance,
            &[body(b)?, body(BALL)?],
            Ok(ball),
        ),
        of(
            "round or eight-sided",
            Quantity::Radius,
            &[side],
            Err(MeasureError::Ambiguous),
        ),
        of(
            "radius of a flat face",
            Quantity::Radius,
            &[top],
            Err(MeasureError::Unsupported),
        ),
    ])
}

/// Measures the bench without a window and gives a table of the answers beside the dimensions.
///
/// # Errors
/// The table, when an answer is not within its own tolerance of the dimension, or is a value where
/// there is none.
pub fn check() -> Result<String, String> {
    let mut scene = bench().map_err(|e| e.to_string())?;
    let (mut features, mut measurer) = (Features::default(), Measurer::default());
    let list = known(&scene, &mut features).map_err(|e| e.to_string())?;
    let mut table = String::new();
    let mut is_right = true;
    let mut line = |name: &str, meant: &str, found: &str, ok: bool| {
        is_right &= ok;
        let mark = if ok { "ok" } else { "WRONG" };
        // Writing to a string does not fail.
        let _ = writeln!(table, "{mark:5} {name:24} {meant:44} {found}");
    };
    for one in &list {
        let found = measurer.measure(&scene, &mut features, &one.query);
        let ok = match (&found, one.answer) {
            (Ok(m), Ok(meant)) => (m.value - meant).abs() <= m.tolerance,
            (Err(e), Err(meant)) => *e == meant,
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => false,
        };
        let meant = one
            .answer
            .map_or_else(|e| e.to_string(), |v| format!("{v:.6}"));
        let text = found.map_or_else(
            |e| e.to_string(),
            |m| {
                let (value, off) = (m.value, m.tolerance);
                format!(
                    "{value:.6} ± {off:.6} {:?}, {}",
                    m.method,
                    m.text(LengthUnit::Mm)
                )
            },
        );
        line(one.name, &meant, &text, ok);
    }
    // The same parts loaded again: the old names must not be used for them.
    if let Some(gap) = list.first() {
        scene = bench().map_err(|e| e.to_string())?;
        let found = measurer.measure(&scene, &mut features, &gap.query);
        let text = found
            .as_ref()
            .map_or_else(ToString::to_string, |m| m.value.to_string());
        let meant = MeasureError::Stale;
        line(
            "after a replaced model",
            &meant.to_string(),
            &text,
            found == Err(meant),
        );
    }
    if is_right { Ok(table) } else { Err(table) }
}

#[cfg(test)]
mod tests {
    /// PV-MEAS-8.1
    #[test]
    fn the_bench_measures_what_it_was_made_with() {
        let table = super::check().unwrap_or_else(|table| panic!("\n{table}"));
        assert_eq!(table.lines().count(), 11, "\n{table}");
    }
}
