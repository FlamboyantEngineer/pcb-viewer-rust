//! The values of a section as a picture made here, for a machine that cannot draw them from buffers.

use ecad_field::geometry::{V3, add, scaled};
use ecad_field::{ColorScale, Ink};
use ecad_model::plane2d;
use egui::{Color32, ColorImage, Rect};

use super::view::AWAY;
use crate::field::pick::{Bound, Picker, probe};
use crate::field::{Inspect, SurfaceSamples};
use crate::scene3d::Scene3dData;

/// Most places that are read for one picture, which bounds what a frame costs whatever the size of
/// the field and of the view.
const MOST: f32 = 20_000.0;
/// The least side of such a place, in points.
const FINEST: f32 = 3.0;

/// How many places a view has along each side.
fn size(rect: Rect) -> [usize; 2] {
    let side = (rect.area() / MOST).sqrt().max(FINEST);
    [rect.width(), rect.height()].map(|v| (v / side).floor().max(1.0) as usize)
}

/// The colour at a place of the picture. As the shaders do, a pattern tells what no colour of the
/// scale can; here it is one of whole places.
fn color(ink: Ink, inspect: Inspect, [i, k]: [usize; 2]) -> Option<[u8; 3]> {
    let is_left_out = if inspect.only_gaps {
        !matches!(ink, Ink::Masked | Ink::NotFinite | Ink::Missing)
    } else {
        ink == Ink::Missing
    };
    if is_left_out {
        return None;
    }
    let striped = |[r, g, b]: [u8; 3], is_striped: bool| {
        let light = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
        let other = if light > 127.0 { 0 } else { 255 };
        if is_striped { [other; 3] } else { [r, g, b] }
    };
    Some(match ink {
        Ink::Color(rgb) => rgb,
        Ink::Below(rgb) => striped(rgb, (i + k).is_multiple_of(3)),
        Ink::Above(rgb) => striped(rgb, (i + 2 * k).is_multiple_of(3)),
        Ink::NotPositive => [if k % 2 == 0 { 158 } else { 115 }; 3],
        Ink::Masked => [if (i + k) % 2 == 0 { 76 } else { 107 }; 3],
        Ink::NotFinite => [255, 0, 191],
        Ink::Missing if (i + k) % 2 == 0 => [38, 97, 199],
        Ink::Missing => [143, 184, 255],
    })
}

/// The values of `bound` over the view, where `place` gives the point of the section at a part of its
/// width and height and `up` is the normal of its plane.
pub(super) fn picture(
    scene: &Scene3dData,
    bound: &[Bound],
    scale: &ColorScale,
    picker: &mut Picker,
    rect: Rect,
    up: V3,
    place: impl Fn([f32; 2]) -> V3,
) -> ColorImage {
    let size = size(rect);
    let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
    let alpha = (scale.opacity() * 255.0).round() as u8;
    for b in bound {
        let Some(on) = b.candidate(scene, None) else {
            continue;
        };
        let samples = &b.part().samples;
        let grid = if let SurfaceSamples::Grid { grid, .. } = samples {
            let corners = grid.outline().map(|p| grid.locate(p).0);
            Some((grid, plane2d::bounds(corners)))
        } else {
            None
        };
        for (n, pixel) in pixels.iter_mut().enumerate() {
            let at = [n % size[0], n / size[0]];
            let p = place([0, 1].map(|j| (at[j] as f32 + 0.5) / size[j] as f32));
            let reading = if let Some((grid, [low, high])) = &grid {
                // Beside the grid nothing is missing.
                let here = grid.locate(p).0;
                if (0..2).any(|k| here[k] < low[k] || here[k] > high[k]) {
                    continue;
                }
                // The samples themselves, whose edge is that of the surface: a volume can take long
                // to answer.
                samples.read(on.mesh, 0, [0.0; 3], p, scale).0
            } else {
                let hit = probe(picker, [&on], add(p, scaled(up, AWAY)), scaled(up, -1.0));
                let Some((_, probe)) = hit else {
                    continue;
                };
                probe.reading
            };
            if let Some([r, g, b]) = color(scale.paint(reading), b.layer.inspect, at) {
                *pixel = Color32::from_rgba_unmultiplied(r, g, b, alpha);
            }
        }
    }
    ColorImage::new(size, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::camera::Camera2d;
    use crate::field::pick::bind_planes;
    use crate::field::{FieldPlane, ResultSurface};
    use ecad_field::{FieldInfo, Grid2, Plane, Reading, Samples, Transform, Validity};
    use egui::{pos2, vec2};

    const VIEW: Rect = Rect::from_min_max(pos2(20.0, 10.0), pos2(420.0, 310.0));

    fn scale() -> ColorScale {
        ColorScale::linear(-10.0, 10.0).unwrap()
    }

    /// The picture of `plane` in a section at `on`, whose coordinates it need not share.
    fn picture_of(plane: FieldPlane, on: &Plane, camera: &Camera2d) -> ColorImage {
        let scene = Scene3dData::default();
        let bound = bind_planes(&scene, &[Arc::new(plane)]);
        let place = |[x, y]: [f32; 2]| {
            let at = VIEW.min + vec2(x, y) * VIEW.size();
            on.point(camera.to_world(VIEW, at).map(f64::from))
        };
        let picker = &mut Picker::default();
        picture(&scene, &bound, &scale(), picker, VIEW, on.normal(), place)
    }

    /// What the picture has at a point of the view.
    fn at(image: &ColorImage, camera: &Camera2d, p: [f32; 2]) -> Color32 {
        let part = (camera.to_screen(VIEW, p) - VIEW.min) / VIEW.size();
        let [w, h] = image.resolution();
        let [i, k] = [part.x * w as f32, part.y * h as f32].map(|v| v as usize);
        image.pixels()[k * w + i]
    }

    /// The colour of a value within half a place, where that is all that may be off.
    fn is_near(got: Color32, x: f32, camera: &Camera2d) {
        let off = 0.6 * (VIEW.area() / MOST).sqrt().max(FINEST) / camera.scale;
        let (low, high) = (x - off, x + off);
        let steps = (0..=20).map(|i| low + (high - low) * i as f32 / 20.0);
        let mut inks = steps.map(|v| scale().paint(Reading::Value(v)));
        let is_one = |ink| matches!(ink, Ink::Color(c) if (0..3).all(|k| c[k].abs_diff(got.to_array()[k]) < 4));
        assert!(got.a() == 255 && inks.any(is_one), "{got:?} at {x}");
    }

    /// PV-FIELD-27.9
    #[test]
    fn a_picture_has_the_values_where_they_are() {
        let camera = Camera2d {
            scale: 30.0,
            ..Camera2d::default()
        };
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let x_axis = plane.point([1.0, 0.0]);
        // The value is the first coordinate of the plane.
        let along = |p: V3| ecad_field::geometry::dot(p, x_axis) as f32;
        let grid = Grid2::over(&plane, [-4.0, -3.0], [4.0, 3.0], [81, 61], |p| {
            let [x, y] = plane.project(p);
            if x < 0.0 && y > 0.0 {
                Reading::None(Validity::NotFinite)
            } else {
                Reading::Value(along(p))
            }
        });
        let scene = Scene3dData::default();
        let info = FieldInfo::default;
        let made = FieldPlane::grid(&scene, info(), scale(), &Arc::new(grid.unwrap())).unwrap();
        let gaps = made.clone();
        let image = picture_of(made, &plane, &camera);
        for p in [[1.0, 1.0], [-3.0, -1.0], [3.5, -2.5]] {
            is_near(at(&image, &camera, p), p[0], &camera);
        }
        let (hole, outside) = ([-2.0, 2.0], [4.5, 0.0]);
        let magenta = Color32::from_rgb(255, 0, 191);
        assert_eq!(at(&image, &camera, hole), magenta);
        assert_eq!(at(&image, &camera, outside), Color32::TRANSPARENT);
        let gaps = gaps.inspected(Inspect {
            only_gaps: true,
            ..Inspect::default()
        });
        let image = picture_of(gaps, &plane, &camera);
        assert_eq!(at(&image, &camera, hole), magenta);
        assert_eq!(at(&image, &camera, [1.0, 1.0]), Color32::TRANSPARENT);
        assert_eq!(at(&image, &camera, outside), Color32::TRANSPARENT);

        // Of triangles, with nothing beside them.
        let corners = [[0.0, 0.0], [4.0, 0.0], [0.0, 3.0]].map(|c| plane.point(c));
        let surface = ResultSurface {
            name: "one",
            positions: &corners.map(|p| p.map(|v| v as f32)),
            indices: &[0, 1, 2],
            transform: Transform::IDENTITY,
            on: None,
        };
        let samples = SurfaceSamples::Vertices(Samples::new(corners.map(along).to_vec()));
        let made = FieldPlane::mesh(&scene, info(), scale(), &plane, &surface, samples);
        let image = picture_of(made.unwrap(), &plane, &camera);
        is_near(at(&image, &camera, [2.0, 0.5]), 2.0, &camera);
        let beside = at(&image, &camera, [3.0, 2.0]);
        assert_eq!(beside, Color32::TRANSPARENT);
    }

    /// PV-FIELD-27.9
    #[test]
    fn a_large_view_reads_no_more_places_than_a_small_one() {
        for side in [vec2(4000.0, 3000.0), vec2(500.0, 9000.0), vec2(2.0, 2.0)] {
            let [w, h] = size(Rect::from_min_size(pos2(0.0, 0.0), side));
            assert!(w > 0 && h > 0 && w * h <= MOST as usize, "{side:?}");
        }
    }
}
