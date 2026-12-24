//! Values along a line.

use crate::geometry::{V3, add, length, scaled, sub};
use crate::{FieldError, Grid2, Reading, Value, Volume, VolumeHit};

/// Most places along one profile.
pub const MAX_PLACES: usize = 1 << 20;

/// Where along a path values are taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spacing {
    /// This many places at equal distances, the first at the start and the last at the end.
    Count(usize),
    /// A place every so many millimetres from the start, and one at the end.
    Step(f64),
}

/// One place of a profile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProfilePoint<T = f32> {
    /// Millimetres along the path from its start.
    pub distance: f64,
    /// The place in the scene.
    pub point: V3,
    /// What the field says there. A gap stays a gap.
    pub hit: VolumeHit<T>,
}

impl<T: Copy> ProfilePoint<T> {
    /// The value there, or why there is none.
    #[must_use]
    pub fn reading(&self) -> Reading<T> {
        self.hit.reading
    }
}

/// The values of a volume along the straight pieces between the points of `path`. A corner of
/// the path has a place only when the spacing meets it. A gap narrower than the spacing can fall
/// between two places, so [`Volume::spacing`] is a good step.
///
/// # Errors
/// [`FieldError::Range`] when the path has no length or is not finite, for fewer than 2 or more
/// than [`MAX_PLACES`] places, or when a step is not above 0.
pub fn profile<T: Value, S: Volume<T> + ?Sized>(
    volume: &S,
    path: &[V3],
    spacing: Spacing,
) -> Result<Vec<ProfilePoint<T>>, FieldError> {
    profile_with(path, spacing, |p| volume.sample(p))
}

/// As [`profile()`], on one grid. Places farther than `reach` from its plane read nothing.
///
/// # Errors
/// As [`profile()`].
pub fn profile_on<T: Value>(
    grid: &Grid2<T>,
    reach: f64,
    path: &[V3],
    spacing: Spacing,
) -> Result<Vec<ProfilePoint<T>>, FieldError> {
    profile_with(path, spacing, |p| {
        let (at, height) = grid.locate(p);
        if height.abs() > reach || !grid.covers(at) {
            return VolumeHit::OUTSIDE;
        }
        let hit = grid.read(at);
        VolumeHit {
            reading: hit.reading,
            sample: Some(hit.sample),
            interpolated: hit.interpolated,
        }
    })
}

/// As [`profile()`], with a value from `read` at each place, for what is neither a volume nor a grid.
///
/// # Errors
/// As [`profile()`].
pub fn profile_with<T: Value>(
    path: &[V3],
    spacing: Spacing,
    mut read: impl FnMut(V3) -> VolumeHit<T>,
) -> Result<Vec<ProfilePoint<T>>, FieldError> {
    let pieces: Vec<(V3, V3, f64)> = path
        .windows(2)
        .map(|w| (w[0], sub(w[1], w[0]), length(sub(w[1], w[0]))))
        .filter(|(_, _, long)| *long != 0.0)
        .collect();
    let total: f64 = pieces.iter().map(|(_, _, long)| long).sum();
    if !(total.is_finite() && total > 0.0) {
        return Err(FieldError::Range);
    }
    let (count, step) = match spacing {
        Spacing::Count(n) if (2..=MAX_PLACES).contains(&n) => (n, total / (n - 1) as f64),
        Spacing::Step(step)
            if step.is_finite() && step > 0.0 && total / step <= (MAX_PLACES - 2) as f64 =>
        {
            // A last step that differs from a whole one by rounding is a whole one.
            ((total / step - 1e-9).ceil().max(1.0) as usize + 1, step)
        }
        Spacing::Count(_) | Spacing::Step(_) => return Err(FieldError::Range),
    };
    let mut out = Vec::with_capacity(count);
    let mut before = 0.0;
    let mut rest = pieces.as_slice();
    for i in 0..count {
        let distance = if i + 1 == count {
            total
        } else {
            i as f64 * step
        };
        while let [(_, _, long), _, ..] = rest
            && distance > before + long
        {
            before += long;
            rest = &rest[1..];
        }
        let Some((start, way, long)) = rest.first() else {
            break;
        };
        let t = ((distance - before) / long).clamp(0.0, 1.0);
        let point = add(*start, scaled(*way, t));
        out.push(ProfilePoint {
            distance,
            point,
            hit: read(point),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Grid3, Plane, Samples, Validity};

    fn linear(p: V3) -> f32 {
        (p[0] + 2.0 * p[1] - 3.0 * p[2]) as f32
    }

    /// 5 by 5 by 5 samples from 0 to 4. The plane x = 2 is masked.
    fn volume() -> Grid3 {
        let readings = (0..125).map(|i| {
            let p = [i % 5, i / 5 % 5, i / 25].map(f64::from);
            if i % 5 == 2 {
                Reading::None(Validity::Masked)
            } else {
                Reading::Value(linear(p))
            }
        });
        let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        Grid3::new([5; 3], [0.0; 3], step, Samples::from_readings(readings)).unwrap()
    }

    #[test]
    fn a_profile_has_the_values_and_the_gaps_of_the_field() {
        let path = [[-1.0, 0.5, 1.0], [4.0, 0.5, 1.0]];
        let got = profile(&volume(), &path, Spacing::Count(21)).unwrap();
        assert_eq!(got.len(), 21);
        for (i, at) in got.iter().enumerate() {
            let x = at.point[0];
            assert!((at.distance - i as f64 * 0.25).abs() < 1e-12);
            assert!((x - (at.distance - 1.0)).abs() < 1e-12);
            match at.reading() {
                Reading::Value(v) => {
                    assert!((0.0..=1.0).contains(&x) || (3.0..=4.0).contains(&x), "{x}");
                    assert!((v - linear(at.point)).abs() < 1e-5);
                }
                Reading::None(Validity::Missing) => assert!(x < 0.0),
                Reading::None(why) => {
                    assert_eq!(why, Validity::Masked);
                    assert!(x > 1.0 && x < 3.0, "{x}");
                }
            }
        }
    }

    #[test]
    fn steps_run_through_the_corners_of_a_path_to_its_end() {
        let path = [[0.0; 3], [0.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.5]];
        let got = profile(&volume(), &path, Spacing::Step(0.4)).unwrap();
        let distances: Vec<f64> = got.iter().map(|p| p.distance).collect();
        for (d, expected) in distances
            .iter()
            .zip([0.0, 0.4, 0.8, 1.2, 1.6, 2.0, 2.4, 2.5])
        {
            assert!((d - expected).abs() < 1e-12);
        }
        assert_eq!(distances.len(), 8);
        assert!((got[3].point[2] - 0.2).abs() < 1e-12);
        assert_eq!(got[7].point, path[3]);
        // Ten steps of a tenth are not eleven.
        let straight = [[0.0; 3], [0.0, 1.0, 0.0]];
        let tenths = profile(&volume(), &straight, Spacing::Step(0.1)).unwrap();
        assert_eq!(tenths.len(), 11);
    }

    #[test]
    fn a_grid_has_a_profile_near_its_plane_only() {
        let plane = Plane::across([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]).unwrap();
        let grid = Grid2::over(&plane, [0.0; 2], [4.0; 2], [5, 5], |p| {
            Reading::Value(linear(p))
        })
        .unwrap();
        let path = [[0.0, 0.0, 1.0], [4.0, 4.0, 1.0]];
        let got = profile_on(&grid, 0.01, &path, Spacing::Count(9)).unwrap();
        for at in &got {
            let v = at.reading().value().unwrap();
            assert!((v - linear(at.point)).abs() < 1e-5);
        }
        assert_eq!(got[2].hit.sample, Some(6));
        let rising = [[1.0, 1.0, 1.0], [1.0, 1.0, 2.0]];
        let got = profile_on(&grid, 0.01, &rising, Spacing::Count(3)).unwrap();
        assert!(got[0].reading().value().is_some());
        assert_eq!(got[1].hit, VolumeHit::OUTSIDE);
    }

    #[test]
    fn profiles_without_a_length_or_an_end_are_refused() {
        let line = [[0.0; 3], [1.0, 0.0, 0.0]];
        let run = |path: &[V3], spacing| profile(&volume(), path, spacing).err();
        for path in [
            &line[..1],
            &[[1.0; 3], [1.0; 3]],
            &[[0.0; 3], [f64::NAN; 3]],
        ] {
            assert_eq!(run(path, Spacing::Count(5)), Some(FieldError::Range));
        }
        for spacing in [
            Spacing::Count(1),
            Spacing::Count(usize::MAX),
            Spacing::Step(0.0),
            Spacing::Step(-1.0),
            Spacing::Step(f64::NAN),
            Spacing::Step(f64::INFINITY),
            Spacing::Step(1e-9),
        ] {
            assert_eq!(run(&line, spacing), Some(FieldError::Range), "{spacing:?}");
        }
    }
}
