//! Clips, field planes and the section view: what is seen through an opening, against the shapes
//! themselves, and values against formulas.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ecad_egui::assembly::LengthUnit;
use ecad_egui::assembly::Pose;
use ecad_egui::field::{Pin, Probe, ResultSurface, SampleId, SurfaceSamples};
use ecad_egui::scene3d::{
    CubePlace, Scene3dData, Scene3dEvents, Scene3dView, ViewCube, ViewPreset,
};
use ecad_egui::section::{Facing, Section, SectionPlane, SectionTool, SectionView, layer_heights};
use ecad_egui::{Clip, FieldPlane, MeshId, PlaneEvent, PlaneGrip, PlaneHandle};
use ecad_egui::{NavigationScheme, Projection, Surroundings, section_controls};
use ecad_field::geometry::{length, sub};
use ecad_field::{
    ColorScale, FieldError, FieldInfo, Grid2, Grid3, Interpolation, Plane, PlaneStack, Reading,
    Samples, Transform, V3, Validity, Volume, VolumeHit,
};
use ecad_model::Board;
use ecad_model::board::{Component, Pad, Track};
use ecad_model::geometry::{Contour, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, SceneOptions, build_scene};

fn linear([x, y, z]: V3) -> f64 {
    x + 2.0 * y - 3.0 * z
}

/// Positions are kept in single precision, 100 mm away at most.
const PRECISION: f64 = 5e-5;

type Block = [V3; 2];

/// A hollow cover without a floor, in the scene of [`scene`].
const COVER: [Block; 2] = [
    [[-6.0, -5.0, 1.0], [6.0, 5.0, 5.0]],
    [[-5.0, -4.0, 0.5], [5.0, 4.0, 4.0]],
];
/// A block under it.
const BLOCK: Block = [[-2.0, -1.5, 1.0], [2.0, 1.5, 3.0]];

fn ring([low, high]: Block) -> Vec<[f64; 2]> {
    let ([x0, y0], [x1, y1]) = ([low[0], low[1]], [high[0], high[1]]);
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// A board of 30 by 20 mm with one wide track on each side, a part on the top and one on the bottom,
/// and over the middle a cover with a block in it.
fn scene() -> Scene3dData {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(100.0, -40.0), p(130.0, -20.0))],
        ..Board::default()
    };
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        b.tracks.push(Track {
            layer,
            width: mm(6.0),
            shape: Shape::Line {
                start: p(105.0, -30.0),
                end: p(125.0, -30.0),
            },
            net: None,
            component: None,
            id: None,
        });
    }
    // The first part is under the cover, beside the block.
    for (x, side) in [(118.5, Side::Top), (106.0, Side::Bottom)] {
        let layer = match side {
            Side::Top => Layer::TOP_COPPER,
            Side::Bottom => Layer::BOTTOM_COPPER,
        };
        let component = Some(b.components.len());
        b.components.push(Component {
            position: p(x, -30.0),
            side,
            ..Component::default()
        });
        b.pads.push(Pad {
            component,
            position: p(x, -30.0),
            size: Size::new(mm(1.6), mm(1.6)),
            copper: Some(LayerSpan {
                from: layer,
                to: layer,
            }),
            ..Pad::default()
        });
    }
    let mut built = build_scene(&b, &SceneOptions::default());
    let metal = built.materials.len();
    let gray = [0.7, 0.7, 0.75, 1.0];
    (built.materials).push(Material::from_srgb_f32("metal", gray, 0.9, 0.3));
    let [outer, inner] = COVER;
    let mut cover = Mesh::new("cover", metal);
    // Its walls and its top, with nothing left open.
    cover.wall(&ring(outer), outer[0][2], outer[1][2], true);
    cover.wall(&ring(inner), outer[0][2], inner[1][2], false);
    cover.flat(&[ring(outer)], outer[1][2], true);
    cover.flat(&[ring(inner)], inner[1][2], false);
    cover.flat(&[ring(outer), ring(inner)], outer[0][2], false);
    let mut block = Mesh::new("block", metal);
    block.prism(&[ring(BLOCK)], BLOCK[0][2], BLOCK[1][2]);
    built.meshes.extend([cover, block]);
    Scene3dData::from_scene(&built, &b, &mut NoModels)
}

fn named(scene: &Scene3dData, name: &str) -> MeshId {
    scene.meshes.iter().find(|m| &*m.name == name).unwrap().id
}

fn info() -> FieldInfo {
    FieldInfo {
        name: "linear".into(),
        unit: "mm".into(),
        ..FieldInfo::default()
    }
}

fn scale() -> ColorScale {
    ColorScale::linear(-60.0, 60.0).unwrap()
}

/// The formula, asked for one point at a time as a host with its own data would answer.
#[derive(Debug, Default)]
struct Formula {
    asked: AtomicUsize,
}

impl Volume<f32> for Formula {
    fn bounds(&self) -> [V3; 2] {
        [[-14.0, -9.0, -3.0], [14.0, 9.0, 6.0]]
    }

    fn sample(&self, p: V3) -> VolumeHit {
        self.asked.fetch_add(1, Ordering::Relaxed);
        // A hole that has no values.
        let reading = if p[0] > 8.0 && p[1] > 2.0 {
            Reading::None(Validity::Masked)
        } else {
            Reading::Value(linear(p) as f32)
        };
        VolumeHit {
            reading,
            sample: None,
            interpolated: true,
        }
    }

    fn spacing(&self, _: V3) -> f64 {
        0.25
    }
}

fn formula_on(scene: &Scene3dData, plane: &Plane) -> FieldPlane {
    let volume: Arc<dyn Volume<f32>> = Arc::new(Formula::default());
    let made = FieldPlane::slice(scene, info(), scale(), &volume, plane, 128, &|| true);
    made.unwrap().unwrap()
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
    cursor: egui::CursorIcon,
}

impl Shown {
    fn new(scene: Arc<Scene3dData>) -> Self {
        let mut shown = Self {
            harness: Harness::new(),
            view: Scene3dView::new(scene),
            cursor: egui::CursorIcon::Default,
        };
        shown.frame();
        shown
    }

    fn frame(&mut self) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        let (view, cursor) = (&mut self.view, &mut self.cursor);
        self.harness.frame_only(|ui| {
            events = view.show(ui, &BTreeSet::new());
            *cursor = ui.ctx().output(|o| o.cursor_icon);
        });
        events
    }

    /// Lets a turn of the camera come to its end.
    fn settle(&mut self) {
        for _ in 0..40 {
            self.frame();
        }
    }

    /// The component under a screen position.
    fn part(&mut self, at: egui::Pos2) -> Option<usize> {
        self.harness.hover(at.x, at.y);
        self.frame();
        self.frame().hovered?.component
    }
}

/// Where a ray is in a block: from and to.
fn within([low, high]: Block, o: V3, d: V3) -> Option<(f64, f64)> {
    let (mut from, mut to) = (0.0_f64, f64::INFINITY);
    for k in 0..3 {
        let (a, b) = ((low[k] - o[k]) / d[k], (high[k] - o[k]) / d[k]);
        from = from.max(a.min(b));
        to = to.min(a.max(b));
    }
    (from < to).then_some((from, to))
}

/// What is left of some stretches of a ray where it is behind every plane.
fn kept(parts: Vec<(f64, f64)>, clip: Option<&Clip>, o: V3, d: V3) -> Option<f64> {
    let planes: Vec<Plane> = clip.into_iter().flat_map(|c| c.planes().copied()).collect();
    let mut first: Option<f64> = None;
    for (mut from, mut to) in parts {
        for plane in &planes {
            let rate = ecad_field::geometry::dot(d, plane.normal());
            let meets = -plane.distance(o) / rate;
            if rate > 0.0 {
                to = to.min(meets);
            } else {
                from = from.max(meets);
            }
        }
        if to - from > 1e-6 {
            first = Some(first.map_or(from, |f| f.min(from)));
        }
    }
    first
}

/// The first distance at which a ray meets the cover, worked out from the two blocks it is made of.
fn cover_at(clip: Option<&Clip>, o: V3, d: V3) -> Option<f64> {
    let (from, to) = within(COVER[0], o, d)?;
    let parts = match within(COVER[1], o, d) {
        Some((a, b)) => vec![(from, a.clamp(from, to)), (b.clamp(from, to), to)],
        None => vec![(from, to)],
    };
    kept(parts, clip, o, d)
}

fn block_at(clip: Option<&Clip>, o: V3, d: V3) -> Option<f64> {
    kept(within(BLOCK, o, d).into_iter().collect(), clip, o, d)
}

fn ray(view: &Scene3dView, at: egui::Pos2) -> (V3, V3) {
    let ndc = [at.x / 400.0 - 1.0, 1.0 - at.y / 300.0];
    let (o, d) = view.camera.ray(ndc, 800.0 / 600.0);
    (o.map(f64::from), d.map(f64::from))
}

/// Compares what is under many screen positions with the shapes. Gives how often the block, the
/// cover and a cut face were seen.
fn compare(shown: &mut Shown, place: &Transform, instance: u32) -> [usize; 3] {
    let back = place.inverse();
    let clip = shown.view.clip.clone();
    // In the frame of the first board, where the shapes are known.
    let own = clip.as_ref().map(|clip| {
        let mut planes = clip.planes().map(|p| {
            let n = back.direction(p.normal());
            Plane::across(back.point(p.origin()), n).unwrap()
        });
        let first = Clip::new(planes.next().unwrap());
        planes
            .next()
            .map_or(first.clone(), |second| first.and(second))
    });
    let scene = Arc::clone(shown.view.data());
    let cuts = |name: &str| {
        let id = MeshId {
            instance,
            ..named(&scene, name)
        };
        own.as_ref()
            .filter(|_| clip.as_ref().is_some_and(|c| c.cuts(id)))
    };
    let mut seen = [0; 3];
    for x in 0..50_u8 {
        for y in 0..38_u8 {
            let at = egui::pos2(f32::from(x) * 16.0 + 3.0, f32::from(y) * 15.7 + 2.0);
            let (o, d) = ray(&shown.view, at);
            let (o, d) = (back.point(o), back.direction(d));
            let probe = shown.view.probe_at(at);
            let near = [block_at(cuts("block"), o, d), cover_at(cuts("cover"), o, d)];
            let far = probe.as_ref().map(|p| length(sub(back.point(p.world), o)));
            let name = (probe.as_ref())
                .filter(|p| p.mesh.is_some_and(|m| m.instance == instance))
                .map(|p| p.name.to_string());
            for (k, expected) in near.into_iter().enumerate() {
                let is = ["block", "cover"][k];
                let hides = near[1 - k];
                let first = expected.filter(|e| hides.is_none_or(|h| *e < h - 1e-3));
                match (first, name.as_deref() == Some(is)) {
                    (Some(first), true) => {
                        let far = far.unwrap();
                        let tolerance = 2e-3;
                        assert!(
                            (far - first).abs() < tolerance,
                            "{at:?}: {far} is not {first}"
                        );
                        seen[k] += 1;
                        seen[2] += usize::from(probe.as_ref().is_some_and(|p| p.cut_face));
                    }
                    // Another thing may hide it, never something farther away.
                    (Some(first), false) => {
                        assert!(far.is_some_and(|f| f < first + 2e-3), "{at:?}: {probe:?}");
                    }
                    (None, true) => {
                        let gap = expected.zip(hides).map(|(a, b)| (a - b).abs());
                        assert!(gap.is_some_and(|g| g < 2e-3), "{at:?}: {probe:?}");
                    }
                    (None, false) => {}
                }
            }
        }
    }
    seen
}

#[test]
fn a_hidden_surface_never_wins_a_pick_through_a_cut() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    // Values far from the shapes, so that there is something to probe.
    let aside = Plane::across([0.0, 0.0, 40.0], [0.0, 0.0, 1.0]).unwrap();
    let plane = Grid2::over(&aside, [40.0; 2], [41.0; 2], [2, 2], |_| {
        Reading::Value(0.0)
    });
    let plane = FieldPlane::grid(&data, info(), scale(), &Arc::new(plane.unwrap())).unwrap();
    shown.view.set_field_planes(vec![Arc::new(plane)]);
    let front = Plane::across([0.0, -0.4, 0.0], [0.0, -1.0, 0.0]).unwrap();
    let level = Plane::across([0.0, 0.0, 2.2], [0.0, 0.0, 1.0]).unwrap();
    let tilted = Plane::across([0.0, 0.5, 2.0], [0.4, -0.7, 0.6]).unwrap();
    let only = [named(&data, "cover")];
    let clips = [
        None,
        Some(Clip::new(front)),
        Some(Clip::new(level)),
        Some(Clip::new(tilted)),
        Some(Clip::new(front).only(only)),
        Some(Clip::slab(front, 1.0).unwrap()),
    ];
    let (mut caps, mut blocks) = (0, [0; 6]);
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (yaw, pitch) in [(-70.0, 35.0), (-90.0, 89.9), (-100.0, -40.0), (60.0, 20.0)] {
            for (clip, blocks) in clips.iter().zip(&mut blocks) {
                shown.view.clip = clip.clone();
                shown.view.camera.yaw = yaw;
                shown.view.camera.pitch = pitch;
                shown.view.camera.projection = projection;
                shown.view.camera.distance = 34.0;
                shown.view.camera.target = [0.0, 0.0, 1.0];
                shown.frame();
                let [block, cover, cut] = compare(&mut shown, &Transform::IDENTITY, 0);
                if clip.is_none() {
                    assert_eq!((block, cut), (0, 0), "the cover is whole");
                    assert_eq!(cover > 50, pitch > 0.0, "from below the board hides it");
                }
                caps += cut;
                *blocks += block;
            }
        }
    }
    assert!(caps > 500, "{caps}");
    assert!(blocks[1..].iter().all(|b| *b > 50), "{blocks:?}");
}

#[test]
fn a_second_board_that_is_turned_is_cut_where_it_is() {
    let one = scene();
    let mut both = one.clone();
    // A third of a turn about a slant axis, and a move.
    let (sin, cos) = 0.6_f64.sin_cos();
    let place = Transform::new([
        cos, sin, 0.0, 0.0, -sin, cos, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 30.0, 12.0, 4.0, 1.0,
    ])
    .unwrap();
    let over = Transform::new([
        1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ])
    .unwrap();
    let place = place.after(&over);
    both.append(&one, &place, 1, 100).unwrap();
    let both = Arc::new(both);
    let mut shown = Shown::new(Arc::clone(&both));
    let aside = Plane::across([0.0, 0.0, 90.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&aside, [40.0; 2], [41.0; 2], [2, 2], |_| {
        Reading::Value(0.0)
    });
    let plane = FieldPlane::grid(&both, info(), scale(), &Arc::new(grid.unwrap())).unwrap();
    shown.view.set_field_planes(vec![Arc::new(plane)]);
    let middle = place.point([0.0, 0.0, 2.0]);
    let mut seen = 0;
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (yaw, pitch) in [(110.0, -35.0), (80.0, -20.0)] {
            let normal = place.direction([0.3, -1.0, 0.1]);
            let plane = Plane::across(middle, normal).unwrap();
            let second = |name: &str| MeshId {
                instance: 1,
                ..named(&one, name)
            };
            for clip in [
                Clip::new(plane),
                Clip::new(plane).only([second("cover"), second("block")]),
            ] {
                shown.view.clip = Some(clip);
                shown.view.camera.projection = projection;
                shown.view.camera.yaw = yaw;
                shown.view.camera.pitch = pitch;
                shown.view.camera.distance = 34.0;
                shown.view.camera.target = middle.map(|v| v as f32);
                shown.frame();
                let [block, cover, cut] = compare(&mut shown, &place, 1);
                assert!(cover > 0, "{yaw} {pitch}");
                seen += block.min(cut);
            }
        }
    }
    assert!(seen > 20, "{seen}");
}

#[test]
fn a_part_under_the_cover_is_picked_through_the_opening_only() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    for projection in [Projection::Perspective, Projection::Parallel] {
        let view = &mut shown.view;
        view.camera.projection = projection;
        view.camera.preset(ViewPreset::Top);
        view.clip = None;
        shown.frame();
        let at = shown.view.project([3.5, 0.0, 1.3]).unwrap();
        assert_eq!(shown.part(at), None, "the cover hides it");
        let level = Plane::across([0.0, 0.0, 3.5], [0.0, 0.0, 1.0]).unwrap();
        shown.view.clip = Some(Clip::new(level).only([named(&data, "cover")]));
        assert_eq!(shown.part(at), Some(0));
        // The part itself is cut away with everything else, and then not in the way.
        let low = Plane::across([0.0, 0.0, 0.81], [0.0, 0.0, 1.0]).unwrap();
        shown.view.clip = Some(Clip::new(low));
        assert_eq!(shown.part(at), None);
        // From below through a board that is cut away.
        shown.view.camera.preset(ViewPreset::Bottom);
        shown.view.clip = None;
        shown.frame();
        let at = shown.view.project([3.5, 0.0, 1.0]).unwrap();
        assert_eq!(shown.part(at), None, "behind the board");
        let up = Plane::across([0.0, 0.0, 0.9], [0.0, 0.0, -1.0]).unwrap();
        shown.view.clip = Some(Clip::new(up));
        assert_eq!(shown.part(at), Some(0), "its cut face");
    }
}

#[test]
fn a_probe_of_a_volume_reads_the_formula_on_any_plane() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    let (mut read, mut masked) = (0, 0);
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (yaw, pitch) in [(-60.0, 40.0), (-90.0, 8.0), (40.0, -50.0)] {
            for section in [
                (Facing::Xy, 5.5),
                (Facing::Xz, 0.7),
                (Facing::Yz, -2.3),
                (
                    Facing::Tilted {
                        tilt: 50.0,
                        turn: -110.0,
                    },
                    1.0,
                ),
            ] {
                let section = SectionPlane {
                    facing: section.0,
                    offset: section.1,
                    reversed: false,
                };
                let plane = section.plane().unwrap();
                let field = formula_on(&data, &plane);
                shown.view.set_field_planes(vec![Arc::new(field)]);
                shown.view.clip = Some(Clip::new(plane));
                shown.view.camera.yaw = yaw;
                shown.view.camera.pitch = pitch;
                shown.view.camera.projection = projection;
                shown.view.fit();
                shown.frame();
                for i in 0..400_u16 {
                    let at = egui::pos2(f32::from(i % 20) * 40.0 + 7.0, f32::from(i / 20) * 30.0);
                    let Some(probe) = shown.view.probe_at(at).filter(|p| p.field.is_some()) else {
                        continue;
                    };
                    assert!(plane.distance(probe.world).abs() < 1e-5);
                    assert_eq!((probe.mesh, &*probe.name), (None, "linear"));
                    match probe.reading {
                        Reading::Value(v) => {
                            let expected = linear(probe.world);
                            assert!((f64::from(v) - expected).abs() < PRECISION, "{probe:?}");
                            assert!(probe.interpolated, "the volume says so");
                            read += 1;
                        }
                        Reading::None(why) => {
                            assert_eq!(why, Validity::Masked);
                            assert!(probe.world[0] > 8.0 && probe.world[1] > 2.0);
                            masked += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(read > 500 && masked > 10, "{read} {masked}");
}

#[test]
fn a_plane_reads_the_same_from_both_sides_and_with_both_views() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    let mut flat = SectionView::default();
    let mut harness = Harness::new();
    for (facing, reversed) in [
        (Facing::Xz, false),
        (Facing::Xz, true),
        (Facing::Yz, false),
        (
            Facing::Tilted {
                tilt: 60.0,
                turn: -80.0,
            },
            false,
        ),
    ] {
        let section = SectionPlane {
            facing,
            offset: 0.5,
            reversed,
        };
        let plane = section.plane().unwrap();
        let field = Arc::new(formula_on(&data, &plane));
        shown.view.set_field_planes(vec![Arc::clone(&field)]);
        shown.view.clip = Some(Clip::new(plane));
        // Straight at the plane.
        let n = plane.normal();
        shown.view.camera.yaw = n[1].atan2(n[0]).to_degrees() as f32;
        shown.view.camera.pitch = n[2].asin().to_degrees() as f32;
        shown.frame();
        for values in [true, false] {
            let content = Section {
                scene: &data,
                plane: &plane,
                field: values.then_some(&field),
                pins: &[],
            };
            if !values {
                // The cut faces alone: the 3D view needs some field to probe at all.
                let aside = Plane::across([0.0, 0.0, 70.0], [0.0, 0.0, 1.0]).unwrap();
                let grid = Grid2::over(&aside, [0.0; 2], [1.0; 2], [2, 2], |_| Reading::Value(0.0));
                let far = FieldPlane::grid(&data, info(), scale(), &Arc::new(grid.unwrap()));
                shown.view.set_field_planes(vec![Arc::new(far.unwrap())]);
                shown.frame();
            }
            harness.frame_only(|ui| {
                flat.show(ui, &content);
            });
            let mut both = 0;
            for i in 0..300_u16 {
                let at = [f64::from(i % 20) - 9.7, f64::from(i / 20) * 0.45 - 1.13];
                let there = plane.point(at);
                let two = flat.probe_at(&content, at);
                let screen = shown.view.project(there.map(|v| v as f32)).unwrap();
                let three = shown.view.probe_at(screen);
                let three = three.filter(|p| plane.distance(p.world).abs() < 1e-4);
                let (Some(two), Some(three)) = (two, three) else {
                    continue;
                };
                assert!(
                    length(sub(two.world, three.world)) < 2e-3,
                    "{two:?} {three:?}"
                );
                assert_eq!((two.mesh, two.cut_face), (three.mesh, three.cut_face));
                assert_eq!(two.sample, three.sample);
                match (two.reading, three.reading) {
                    (Reading::Value(a), Reading::Value(b)) => {
                        assert!((a - b).abs() < 5e-3);
                        assert!((f64::from(a) - linear(two.world)).abs() < PRECISION);
                    }
                    (a, b) => assert_eq!(a, b),
                }
                both += 1;
            }
            assert!(both > 20, "{facing:?} {values}: {both}");
        }
    }
}

#[test]
fn layers_of_a_stack_are_shown_as_they_are_and_nothing_between_them() {
    let data = Arc::new(scene());
    let at = |z: f64| Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap();
    let heights = [-0.79, 0.013, 0.79];
    let grids = heights.map(|z| {
        let value = |p: V3| Reading::Value(linear(p) as f32);
        Grid2::over(&at(z), [-9.0, -6.0], [9.0, 6.0], [19, 13], value).unwrap()
    });
    let stack = PlaneStack::new(grids.to_vec(), 0.005).unwrap();
    let volume: Arc<dyn Volume<f32>> = Arc::new(stack.clone());
    let slice = |plane: &Plane, volume: &Arc<dyn Volume<f32>>| {
        let made = FieldPlane::slice(&data, info(), scale(), volume, plane, 64, &|| true);
        made.unwrap()
    };
    // A plane a little beside the layer gives the numbers of the layer, not new ones.
    let near = slice(&at(0.015), &volume).unwrap();
    let given = near.samples().unwrap();
    assert_eq!(given.samples().version(), grids[1].samples().version());
    let mut flat = SectionView::default();
    let mut harness = Harness::new();
    let plane = at(0.015);
    let near = Arc::new(near);
    let content = Section {
        scene: &data,
        plane: &plane,
        field: Some(&near),
        pins: &[],
    };
    harness.frame_only(|ui| {
        flat.show(ui, &content);
    });
    let on = flat.probe_at(&content, [3.0, 2.0]).unwrap();
    assert_eq!(on.sample, Some(SampleId::Grid(8 * 19 + 12)));
    assert!(!on.interpolated, "a sample itself");
    assert_eq!(on.reading, grids[1].samples().get(8 * 19 + 12));
    let beside = flat.probe_at(&content, [3.4, 2.0]).unwrap();
    assert!(beside.interpolated);

    let between = slice(&at(0.4), &volume).unwrap();
    assert_eq!(between.stats().valid, 0, "nothing is known there");
    let allowed: Arc<dyn Volume<f32>> = Arc::new(stack.with_max_gap(1.0).unwrap());
    let between = Arc::new(slice(&at(0.4), &allowed).unwrap());
    let plane = at(0.4);
    let content = Section {
        field: Some(&between),
        plane: &plane,
        ..content
    };
    harness.frame_only(|ui| {
        flat.show(ui, &content);
    });
    let mixed = flat.probe_at(&content, [3.0, 2.0]).unwrap();
    assert!(mixed.interpolated, "and it says so");
    assert!((f64::from(mixed.reading.value().unwrap()) - linear(mixed.world)).abs() < PRECISION);
}

#[test]
fn lines_of_a_phase_cross_the_end_of_the_turn_and_do_not_run_along_it() {
    let data = scene();
    let turning = |x: f64| ((x * 40.0 + 180.0).rem_euclid(360.0) - 180.0) as f32;
    let plane = Plane::across([0.0, 0.0, 6.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&plane, [-9.0, -2.0], [9.0, 2.0], [181, 5], |p| {
        Reading::Value(turning(p[0] + 0.03))
    });
    let scale = ColorScale::cyclic(-180.0, 360.0).unwrap();
    let scale = scale.with_isolines(Some(90.0)).unwrap();
    let made = FieldPlane::grid(&data, info(), scale, &Arc::new(grid.unwrap())).unwrap();
    let lines = &made.contours().unwrap().lines;
    // 18 mm are two turns, each with four levels.
    assert_eq!(lines.len(), 8);
    for line in lines {
        for p in &line.points {
            let off = f64::from(turning(p[0] + 0.03) - line.level).rem_euclid(360.0);
            assert!(!(0.01..=359.99).contains(&off), "{} at {p:?}", line.level);
        }
    }
}

#[test]
fn cells_stay_cells_in_a_slice() {
    let data = scene();
    let values: Vec<f32> = (0..64).map(|i| i as f32).collect();
    let step = [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]];
    let grid = Grid3::new([4; 3], [-3.0; 3], step, Samples::new(values)).unwrap();
    let cells: Arc<dyn Volume<f32>> = Arc::new(grid.with_interpolation(Interpolation::Nearest));
    let plane = Plane::across([0.0, 0.3, 0.0], [0.0, -1.0, 0.0]).unwrap();
    let made = FieldPlane::slice(&data, info(), scale(), &cells, &plane, 64, &|| true);
    let made = made.unwrap().unwrap();
    let samples = made.samples().unwrap();
    assert_eq!(samples.interpolation, Interpolation::Nearest);
    let whole: Vec<f32> = samples
        .samples()
        .iter()
        .filter_map(Reading::value)
        .collect();
    assert!(whole.len() > 10 && whole.iter().all(|v| v.fract() == 0.0));
}

/// PV-FIELD-20.4, PV-FIELD-25.4
#[test]
fn a_slice_shows_the_cell_that_a_probe_reads() {
    let data = scene();
    let values: Vec<f32> = (0..64).map(|i| i as f32).collect();
    // As high as they are wide, and flat.
    for high in [2.0, 0.3] {
        let steps = [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, high]];
        let grid = Grid3::new([4; 3], [-3.0; 3], steps, Samples::new(values.clone())).unwrap();
        let cells: Arc<dyn Volume<f32>> = Arc::new(grid.with_interpolation(Interpolation::Nearest));
        let slice = |normal: [f64; 3]| {
            let plane = Plane::across([0.0, 0.3, 0.0], normal).unwrap();
            let made = FieldPlane::slice(&data, info(), scale(), &cells, &plane, 64, &|| true);
            made.unwrap().unwrap()
        };
        // How many of many places have another cell in the picture than in the volume.
        let wrong = |made: &FieldPlane| {
            let (mut wrong, mut all) = (0, 0);
            for (i, j) in (0..200).flat_map(|i| (0..200).map(move |j| (i, j))) {
                let at = [i, j].map(|k| -5.0 + 0.05 * (f64::from(k) + 0.5));
                let p = made.plane().point(at);
                let shown = made.samples().unwrap().sample(p, 0.01).reading;
                all += 1;
                wrong += usize::from(shown != cells.sample(p).reading);
            }
            f64::from(wrong as u32) / f64::from(all)
        };
        let level = slice([0.0, -1.0, 0.0]);
        assert_eq!(level.samples().unwrap().size(), [4, 4]);
        assert_eq!(wrong(&level), 0.0);
        // The borders of cells that a tilted plane cuts are made of small steps.
        let tilted = wrong(&slice([0.3, -1.0, 0.4]));
        assert!(tilted < 0.15, "{tilted}");
    }
}

#[test]
fn slicing_stops_when_told_and_misses_are_no_errors() {
    let data = scene();
    let formula = Arc::new(Formula::default());
    let volume: Arc<dyn Volume<f32>> = formula.clone();
    let slice = |plane: &Plane, side: usize, go: &dyn Fn() -> bool| {
        let made = FieldPlane::slice(&data, info(), scale(), &volume, plane, side, go);
        made.map(|m| m.is_some())
    };
    let level = |z: f64| Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap();
    assert_eq!(slice(&level(0.0), 64, &|| false), Ok(false));
    assert_eq!(formula.asked.load(Ordering::Relaxed), 0);
    assert_eq!(slice(&level(7.0), 64, &|| true), Ok(false));
    assert_eq!(slice(&level(0.0), 1, &|| true), Err(FieldError::Size));
    assert_eq!(slice(&level(0.0), 64, &|| true), Ok(true));
    let asked = formula.asked.load(Ordering::Relaxed);
    assert!((64..=64 * 64).contains(&asked), "{asked}");
}

#[test]
fn a_mesh_of_the_host_is_a_plane_with_its_own_holes() {
    let data = Arc::new(scene());
    let plane = Plane::across([0.0, 0.0, 6.0], [0.0, 0.0, 1.0]).unwrap();
    // Two of the four quarters of a square.
    let positions = [
        [0.0, 0.0, 6.0],
        [4.0, 0.0, 6.0],
        [0.0, 4.0, 6.0],
        [-4.0, 0.0, 6.0],
    ];
    let surface = ResultSurface {
        name: "quarters",
        positions: &positions,
        indices: &[0, 1, 2, 0, 2, 3],
        transform: Transform::IDENTITY,
        on: None,
    };
    let values: Vec<f32> = positions.map(|p| linear(p.map(f64::from)) as f32).to_vec();
    let samples = || SurfaceSamples::Vertices(Samples::new(values.clone()));
    let made = FieldPlane::mesh(&data, info(), scale(), &plane, &surface, samples()).unwrap();
    let mut shown = Shown::new(Arc::clone(&data));
    shown.view.camera.preset(ViewPreset::Top);
    shown.view.set_field_planes(vec![Arc::new(made)]);
    shown.frame();
    let at = |shown: &mut Shown, p: [f32; 3]| {
        let at = shown.view.project(p).unwrap();
        shown.view.probe_at(at)
    };
    let on = at(&mut shown, [1.0, 1.0, 6.0]).unwrap();
    assert!((f64::from(on.reading.value().unwrap()) - linear(on.world)).abs() < PRECISION);
    let beside = at(&mut shown, [1.0, -2.0, 6.0]).unwrap();
    assert_eq!((beside.field, &*beside.name), (None, "cover"));
    let off = plane.moved(0.1);
    let refused = FieldPlane::mesh(&data, info(), scale(), &off, &surface, samples());
    assert_eq!(refused.err(), Some(FieldError::Range));
}

#[test]
fn a_clip_takes_a_plane_and_the_pins_only_where_it_should() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    shown.view.camera.preset(ViewPreset::Top);
    let level = Plane::across([0.0, 0.0, 5.5], [0.0, 0.0, 1.0]).unwrap();
    let field = formula_on(&data, &level);
    let right = Plane::across([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
    let at = |shown: &mut Shown, x: f32| {
        shown.frame();
        let at = shown.view.project([x, 0.0, 5.5]).unwrap();
        shown.view.probe_at(at)
    };
    shown.view.clip = Some(Clip::new(right));
    shown.view.set_field_planes(vec![Arc::new(field.clone())]);
    assert!(
        at(&mut shown, 3.0).unwrap().field.is_some(),
        "it stays whole"
    );
    shown.view.set_field_planes(vec![Arc::new(field.clipped())]);
    assert!(at(&mut shown, -3.0).unwrap().field.is_some());
    assert!(at(&mut shown, 3.0).is_none_or(|p| p.field.is_none()));
    // A clip of some bodies is not one of the plane.
    shown.view.clip = Some(Clip::new(right).only([named(&data, "cover")]));
    assert!(at(&mut shown, 3.0).unwrap().field.is_some());
}

#[test]
fn a_pin_keeps_its_place_while_the_plane_moves_on() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    let section = |offset: f64| SectionPlane {
        facing: Facing::Xz,
        offset,
        reversed: false,
    };
    let here = section(0.5).plane().unwrap();
    let field = Arc::new(formula_on(&data, &here));
    shown.view.camera.preset(ViewPreset::Front);
    shown.view.clip = Some(Clip::new(here));
    shown.view.set_field_planes(vec![Arc::clone(&field)]);
    shown.frame();
    let at = shown.view.project([7.0, 0.5, 2.0]).unwrap();
    let probe = shown.view.probe_at(at).unwrap();
    let pins = [Pin {
        probe: probe.clone(),
        label: "1".into(),
    }];
    let mut flat = SectionView::default();
    let mut harness = Harness::new();
    let mut click = |plane: &Plane, field: &Arc<FieldPlane>, flat: &mut SectionView| {
        let content = Section {
            scene: &data,
            plane,
            field: Some(field),
            pins: &pins,
        };
        harness.frame_only(|ui| {
            flat.show(ui, &content);
        });
        let [x, y] = plane.project(probe.world).map(|v| v as f32);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let at = flat.camera.to_screen(window, [x, y]);
        harness.click(at.x, at.y);
        let mut events = None;
        harness.frame_only(|ui| events = Some(flat.show(ui, &content)));
        events.unwrap()
    };
    let events = click(&here, &field, &mut flat);
    assert_eq!(events.pin_clicked, Some(0));
    let again = events.probe_clicked.unwrap();
    assert!((again.reading.value().unwrap() - probe.reading.value().unwrap()).abs() < 1e-2);
    let camera = flat.camera;
    let there = section(1.5).plane().unwrap();
    let moved = Arc::new(formula_on(&data, &there));
    assert_eq!(click(&there, &moved, &mut flat).pin_clicked, None);
    assert_eq!(flat.camera, camera, "the view stays");
    // The value of the place, not of the moved plane.
    shown.view.set_field_planes(vec![moved]);
    assert_eq!(shown.view.read_again(&probe), Some(probe.clone()));
    let across = SectionPlane {
        facing: Facing::Yz,
        ..section(0.0)
    };
    let across = across.plane().unwrap();
    let other = Arc::new(formula_on(&data, &across));
    click(&across, &other, &mut flat);
    assert_ne!(flat.camera, camera, "another direction is fitted");
}

/// PV-FIELD-26.10
#[test]
fn a_view_is_cut_by_the_switch_of_the_host() {
    let mut shown = Shown::new(Arc::new(scene()));
    let mut tool = SectionTool::default();
    shown.view.set_section(&tool);
    assert!(shown.view.clip.is_none() && shown.view.plane_handle.is_none());
    tool.toggle(shown.view.data(), &shown.view.camera);
    let first = tool.section().unwrap();
    shown.view.set_section(&tool);
    shown.frame();
    let at = shown.view.plane_handle_position(PlaneGrip::Move).unwrap();
    let normal = first.plane().unwrap().normal();
    let from = shown.view.project([0.0; 3]).unwrap();
    let to = shown.view.project(normal.map(|v| v as f32 * 3.0)).unwrap();
    shown.harness.hover(at.x, at.y);
    shown.frame();
    shown.harness.primary(at.x, at.y, true);
    shown.frame();
    let to = at + (to - from);
    shown.harness.hover(to.x, to.y);
    let mut follow = |shown: &mut Shown| {
        let is_other = tool.follow(&shown.frame().plane);
        shown.view.set_section(&tool);
        (is_other, tool)
    };
    let (is_other, tool_now) = follow(&mut shown);
    assert!(!is_other, "a drag is one change, at its end");
    assert_ne!(tool_now.shown(), Some(first));
    let there = tool_now.shown().unwrap().plane().unwrap();
    assert_eq!(
        shown.view.clip,
        Some(Clip::new(there)),
        "the cut goes along"
    );
    shown.harness.primary(to.x, to.y, false);
    let (is_other, mut tool) = follow(&mut shown);
    assert!(is_other && tool.section() == tool_now.shown());
    tool.set_handles(false);
    shown.view.set_section(&tool);
    assert!(shown.view.clip.is_some() && shown.view.plane_handle.is_none());
}

#[test]
fn the_handle_moves_the_plane_and_not_the_camera() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    let heights = layer_heights(&data);
    let labels: Vec<_> = heights.iter().map(ToString::to_string).collect();
    assert_eq!(labels, ["Top copper", "Middle", "Bottom copper"]);
    let foil = data
        .meshes
        .iter()
        .find(|m| &*m.name == "copper_top")
        .unwrap();
    let top = foil
        .vertices
        .as_chunks::<6>()
        .0
        .iter()
        .map(|v| v[2])
        .fold(f32::MIN, f32::max);
    assert!((heights[0].z - f64::from(top)).abs() < 1e-6, "{heights:?}");
    for (facing, projection) in [
        (Facing::Xy, Projection::Perspective),
        (Facing::Xz, Projection::Parallel),
        (Facing::Yz, Projection::Perspective),
    ] {
        let mut section = SectionPlane {
            facing,
            offset: 2.0,
            reversed: false,
        };
        shown.view.camera.projection = projection;
        shown.view.plane_handle = Some(PlaneHandle::new(section.plane().unwrap()));
        shown.frame();
        shown.frame();
        let camera = shown.view.camera;
        let at = shown.view.plane_handle_position(PlaneGrip::Move).unwrap();
        shown.harness.hover(at.x, at.y);
        shown.frame();
        shown.harness.primary(at.x, at.y, true);
        shown.frame();
        // Along the normal, as far as 3 mm are on the screen.
        let from = shown.view.project([0.0; 3]).unwrap();
        let axis = section.axis().map(|v| v as f32 * 3.0);
        let way = shown.view.project(axis).unwrap() - from;
        let mut last = None;
        for step in 1..=6_u8 {
            let to = at + way * (f32::from(step) / 6.0);
            shown.harness.hover(to.x, to.y);
            for event in shown.frame().plane {
                section.follow(&event, &[]);
                shown.view.plane_handle = Some(PlaneHandle::new(section.plane().unwrap()));
                if let PlaneEvent::Previewed { reach, .. } = event {
                    last = Some(reach);
                }
            }
        }
        let moved = section.offset - 2.0;
        assert!((2.0..4.5).contains(&moved), "{facing:?}: {moved}");
        assert!(last.unwrap() > 0.0);
        assert_eq!(shown.view.camera, camera);
        shown.harness.primary(at.x + way.x, at.y + way.y, false);
        assert!(matches!(
            shown.frame().plane[..],
            [PlaneEvent::Committed { .. }]
        ));
        // Beside the handle a drag still turns the view.
        shown.view.plane_handle = None;
        shown.harness.primary(20.0, 580.0, true);
        shown.frame();
        shown.harness.hover(60.0, 560.0);
        shown.frame();
        assert_ne!(shown.view.camera.yaw, camera.yaw);
        shown.harness.primary(60.0, 560.0, false);
        shown.frame();
        shown.view.camera = camera;
    }
}

/// PV-V3D-3.8
#[test]
fn a_click_on_the_cube_turns_the_view_and_does_nothing_else() {
    let mut shown = Shown::new(Arc::new(scene()));
    shown.view.view_cube = Some(ViewCube::default());
    shown.frame();
    for (place @ [x, y, z], [yaw, pitch]) in [
        ([1, -1, 1], [-45.0, 35.264_39]),
        ([0, -1, 1], [-90.0, 45.0]),
        ([0, 0, 1], [-90.0, 89.9]),
        ([0, -1, 1], [-90.0, 45.0]),
        ([0, -1, 0], [-90.0, 0.0]),
    ] {
        let at = shown
            .view
            .view_cube_position(CubePlace::new(x, y, z).unwrap())
            .unwrap();
        let before = shown.view.camera;
        shown.harness.click(at.x, at.y);
        let events = shown.frame();
        assert_eq!(events.clicked, None, "{place:?}");
        shown.settle();
        let now = shown.view.camera;
        assert!((now.yaw - yaw).abs() < 1e-3, "{place:?} {now:?}");
        assert!((now.pitch - pitch).abs() < 1e-3, "{place:?} {now:?}");
        assert_eq!((now.target, now.distance), (before.target, before.distance));
        shown.frame();
    }
    // Its back is not there to click.
    assert_eq!(shown.view.view_cube_position(CubePlace::BACK), None);
}

/// PV-V3D-3.8
#[test]
fn a_click_on_the_cube_counts_where_it_was_made() {
    let mut shown = Shown::new(Arc::new(scene()));
    shown.view.view_cube = Some(ViewCube::default());
    shown.view.turn_seconds = 0.0;
    shown.frame();
    let place = |shown: &Shown, [x, y, z]: [i8; 3]| {
        let place = CubePlace::new(x, y, z).unwrap();
        shown.view.view_cube_position(place).unwrap()
    };
    let at = place(&shown, [0, 0, 1]);
    shown.harness.click(at.x, at.y);
    // In a slow frame the hand is on its way out of the cube, and comes back for a click elsewhere on it.
    shown.harness.hover(400.0, 300.0);
    shown.frame();
    let top = shown.view.camera;
    assert!((top.pitch - 89.9).abs() < 1e-3, "{top:?}");
    let edge = place(&shown, [0, -1, 1]);
    shown.harness.click(edge.x, edge.y);
    shown.harness.hover(at.x, at.y);
    shown.frame();
    let now = shown.view.camera;
    assert!((now.pitch - 45.0).abs() < 1e-3, "{now:?}");
}

/// PV-V3D-3.9
#[test]
fn the_arrows_beside_the_cube_turn_by_a_quarter_and_are_there_only_square_on() {
    use ecad_egui::scene3d::CubeArrow;
    let mut shown = Shown::new(Arc::new(scene()));
    shown.view.view_cube = Some(ViewCube::default());
    shown.frame();
    assert_eq!(shown.view.view_cube_arrow_position(CubeArrow::Up), None);
    shown.view.camera.look_from(CubePlace::FRONT);
    let start = shown.view.camera;
    shown.frame();
    for (arrow, [yaw, pitch, roll]) in [
        (CubeArrow::Right, [0.0, 0.0, 0.0]),
        (CubeArrow::Left, [-90.0, 0.0, 0.0]),
        (CubeArrow::Up, [-90.0, 89.9, 0.0]),
        (CubeArrow::Down, [-90.0, 0.0, 0.0]),
        (CubeArrow::Clockwise, [-90.0, 0.0, 90.0]),
        (CubeArrow::CounterClockwise, [-90.0, 0.0, 0.0]),
    ] {
        let at = shown.view.view_cube_arrow_position(arrow).unwrap();
        shown.harness.click(at.x, at.y);
        let events = shown.frame();
        assert_eq!(events.clicked, None, "{arrow:?}");
        // The arrows stay where they are while the view turns.
        assert_eq!(shown.view.view_cube_arrow_position(arrow), Some(at));
        shown.settle();
        let now = shown.view.camera;
        let got = [now.yaw, now.pitch, now.roll];
        let is_there = got
            .iter()
            .zip([yaw, pitch, roll])
            .all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(is_there, "{arrow:?} {got:?}");
        assert_eq!((now.target, now.distance), (start.target, start.distance));
        shown.frame();
    }
}

#[test]
fn a_cut_changes_no_scene_and_is_idle_when_it_is_done() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    let before: Vec<_> = data
        .meshes
        .iter()
        .map(|m| Arc::as_ptr(&m.vertices))
        .collect();
    let mut flat = SectionView::default();
    let mut harness = Harness::new();
    for step in 0..20_u8 {
        let y = f64::from(step) * 0.3 - 3.0;
        let plane = Plane::across([0.0, y, 0.0], [0.0, -1.0, 0.0]).unwrap();
        shown.view.clip = Some(Clip::new(plane));
        shown.frame();
        harness.frame_only(|ui| {
            let content = Section {
                scene: &data,
                plane: &plane,
                field: None,
                pins: &[],
            };
            flat.show(ui, &content);
        });
    }
    assert!(Arc::ptr_eq(shown.view.data(), &data));
    let after = shown.view.data().meshes.iter();
    assert!(after.map(|m| Arc::as_ptr(&m.vertices)).eq(before));
    let whole = flat.bodies(&data);
    assert!(whole.len() > 3, "{} bodies are cut", whole.len());
    let mut waits = false;
    for _ in 0..40 {
        shown.frame();
        waits = shown.harness.ctx.has_requested_repaint();
    }
    assert!(!waits, "idle frames ask for more");
}

/// PV-FIELD-27.10
#[test]
fn a_click_in_a_section_counts_where_it_was_made() {
    let data = Arc::new(scene());
    let plane = Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
    let (mut flat, mut harness) = (SectionView::default(), Harness::new());
    let frame = |harness: &mut Harness, flat: &mut SectionView| {
        let mut events = None;
        harness.frame_only(|ui| {
            let content = Section {
                scene: &data,
                plane: &plane,
                field: None,
                pins: &[],
            };
            events = Some(flat.show(ui, &content));
        });
        events.unwrap()
    };
    frame(&mut harness, &mut flat);
    // The laminate, and a corner of the view with nothing in it.
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let body = plane.project([9.0, 0.0, 0.5]).map(|v| v as f32);
    let body = flat.camera.to_screen(window, body);
    let mut click = |at: egui::Pos2, then: egui::Pos2| {
        harness.click(at.x, at.y);
        harness.hover(then.x, then.y);
        frame(&mut harness, &mut flat).probe_clicked.map(|p| p.name)
    };
    let empty = egui::pos2(5.0, 5.0);
    let there = click(body, body);
    assert!(there.is_some());
    assert_eq!(click(empty, empty), None);
    assert_eq!(click(body, empty), there);
    assert_eq!(click(empty, body), None);
}

#[test]
fn an_idle_section_view_asks_for_no_frame() {
    let data = Arc::new(scene());
    let plane = Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
    let field = Arc::new(formula_on(&data, &plane));
    let (mut flat, mut harness) = (SectionView::default(), Harness::new());
    let mut waits = true;
    for _ in 0..40 {
        harness.frame_only(|ui| {
            let content = Section {
                scene: &data,
                plane: &plane,
                field: Some(&field),
                pins: &[],
            };
            flat.show(ui, &content);
        });
        waits = harness.ctx.has_requested_repaint();
    }
    assert!(!waits);
}

#[test]
fn large_bodies_are_cut_over_several_frames() {
    // Three columns of thin rings, 200 000 triangles each, as three parts.
    let gray = [0.7, 0.7, 0.7, 1.0];
    let column = |i: u8| {
        let mut mesh = Mesh::new(format!("column_{i}"), 0);
        let round = (0..50_u8).map(|k| {
            let (sin, cos) = (f64::from(k) * std::f64::consts::TAU / 50.0).sin_cos();
            [f64::from(i) * 5.0 + 2.0 * cos, 2.0 * sin]
        });
        let round: Vec<_> = round.collect();
        for k in 0..2000_u16 {
            let z = f64::from(k) * 0.002;
            mesh.wall(&round, z, z + 0.002, true);
        }
        Scene3dData::from_meshes([(mesh, Material::from_srgb_f32("metal", gray, 0.9, 0.3))])
    };
    let columns = [0, 1, 2].map(column);
    let parts = (1..)
        .zip(&columns)
        .map(|(i, part)| (i, part, Transform::IDENTITY));
    let data = Scene3dData::assembled(parts).unwrap();
    let mut shown = Shown {
        harness: Harness::new(),
        view: Scene3dView::new(Arc::new(data)),
        cursor: egui::CursorIcon::Default,
    };
    let level = Plane::across([0.0, 0.0, 2.001], [0.0, 0.0, 1.0]).unwrap();
    shown.view.clip = Some(Clip::new(level));
    shown.view.camera.preset(ViewPreset::Top);
    let aside = Plane::across([0.0, 0.0, 40.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&aside, [40.0; 2], [41.0; 2], [2, 2], |_| {
        Reading::Value(0.0)
    });
    let far = FieldPlane::grid(shown.view.data(), info(), scale(), &Arc::new(grid.unwrap()));
    shown.view.set_field_planes(vec![Arc::new(far.unwrap())]);
    let mut faces = Vec::new();
    for _ in 0..3 {
        shown.frame();
        let seen = [0.0, 5.0, 10.0].map(|x| {
            let at = shown.view.project([x, 0.0, 2.001]).unwrap();
            shown.view.probe_at(at).is_some_and(|p| p.cut_face)
        });
        let more = shown.harness.ctx.has_requested_repaint();
        faces.push((seen.iter().filter(|s| **s).count(), more));
    }
    assert_eq!(faces[0], (1, true), "{faces:?}");
    assert_eq!(faces[2].0, 3, "{faces:?}");
}

#[test]
fn what_surrounds_a_plane_is_seen_through_when_asked() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data));
    shown.view.camera.preset(ViewPreset::Top);
    // Inside the cover.
    let level = Plane::across([0.0, 0.0, 3.5], [0.0, 0.0, 1.0]).unwrap();
    shown
        .view
        .set_field_planes(vec![Arc::new(formula_on(&data, &level))]);
    let mut at = |around: Surroundings| -> Probe {
        shown.view.surroundings = around;
        shown.frame();
        let at = shown.view.project([1.0, 1.0, 3.5]).unwrap();
        shown.view.probe_at(at).unwrap()
    };
    assert_eq!(&*at(Surroundings::Solid).name, "cover");
    for around in [
        Surroundings::Ghost(0.2),
        Surroundings::Hidden,
        Surroundings::Through,
    ] {
        assert!(at(around).field.is_some(), "{around:?}");
    }
}

#[test]
fn a_section_of_the_board_has_its_foil_and_no_filled_holes() {
    let data = Arc::new(scene());
    let mut flat = SectionView::default();
    let mut harness = Harness::new();
    let mut at = |plane: &Plane, p: V3| {
        let content = Section {
            scene: &data,
            plane,
            field: None,
            pins: &[],
        };
        harness.frame_only(|ui| {
            flat.show(ui, &content);
        });
        let probe = flat.probe_at(&content, plane.project(p));
        probe.map(|p| p.name.to_string())
    };
    let front = Plane::across([0.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
    for (z, name) in [
        (0.0, Some("board_faces")),
        (0.77, Some("copper_top")),
        (-0.77, Some("copper_bottom")),
        (4.5, Some("cover")),
        (2.0, Some("block")),
        (3.5, None),
    ] {
        assert_eq!(at(&front, [0.0, 0.0, z]).as_deref(), name, "at {z}");
    }
    // Beside the track the mask lies on the laminate.
    assert_eq!(at(&front, [-14.0, 0.0, 0.77]).as_deref(), Some("mask_top"));
    let in_foil = Plane::across([0.0, 0.0, 0.77], [0.0, 0.0, 1.0]).unwrap();
    assert_eq!(
        at(&in_foil, [-7.0, 1.0, 0.77]).as_deref(),
        Some("copper_top")
    );
}

/// PV-FIELD-27.1: the numbers stand where the values are, whatever axes the grid has.
#[test]
fn lines_of_a_grid_with_other_axes_run_over_their_own_values() {
    let data = Arc::new(scene());
    let level = Plane::across([0.0, 0.0, 6.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&level, [-7.0, -6.0], [9.0, 4.0], [17, 11], |p| {
        Reading::Value(p[0] as f32)
    });
    let scale = ColorScale::linear(-20.0, 20.0).unwrap();
    let scale = scale.with_isolines(Some(3.0)).unwrap();
    let field = FieldPlane::grid(&data, info(), scale, &Arc::new(grid.unwrap())).unwrap();
    let field = Arc::new(field);
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    for plane in [level, level.reversed()] {
        let content = Section {
            scene: &data,
            plane: &plane,
            field: Some(&field),
            pins: &[],
        };
        let mut flat = SectionView::default();
        let out = Harness::new().output(|ui| {
            flat.show(ui, &content);
        });
        let labels: Vec<_> = (out.shapes.iter())
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(text) if text.galley.text() == "3" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .collect();
        assert_eq!(labels.len(), 1);
        let at = flat.camera.to_world(window, labels[0]).map(f64::from);
        let read = flat.probe_at(&content, at).unwrap().reading;
        assert!((read.value().unwrap() - 3.0).abs() < 0.1, "{read:?}");
    }
}

/// PV-FIELD-27.4
#[test]
fn only_values_in_the_plane_are_framed() {
    let data = Arc::new(scene());
    let of = |plane: &Plane| {
        let [from, to] = [[60.0, 50.0], [90.0, 70.0]];
        let grid = Grid2::over(plane, from, to, [4, 3], |_| Reading::Value(1.0));
        let made = FieldPlane::grid(&data, info(), scale(), &Arc::new(grid.unwrap()));
        Arc::new(made.unwrap())
    };
    let level = |z: f64| Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap();
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let camera = |plane: &Plane, field: Option<&Arc<FieldPlane>>| {
        let mut flat = SectionView::default();
        Harness::new().frame_only(|ui| {
            let content = Section {
                scene: &data,
                plane,
                field,
                pins: &[],
            };
            flat.show(ui, &content);
        });
        flat.camera
    };
    let (here, there) = (of(&level(0.0)), of(&level(9.0)));
    let alone = camera(&level(0.0), None);
    assert_eq!(camera(&level(0.0), Some(&there)), alone);
    for plane in [level(0.0), level(0.0).reversed()] {
        let fitted = camera(&plane, Some(&here));
        for [x, y] in [[60.0, 50.0], [90.0, 50.0], [90.0, 70.0], [60.0, 70.0]] {
            let at = plane.project([x, y, 0.0]).map(|v| v as f32);
            let at = fitted.to_screen(window, at);
            assert!(window.contains(at), "{at:?}");
        }
    }
}

/// PV-FIELD-27.7
#[test]
fn a_part_that_was_moved_is_cut_where_it_is_now() {
    let one = scene();
    let mut both = one.clone();
    let place = |x: f64| Pose::at([x, 0.0, 0.0]);
    let at = place(40.0).transform().unwrap();
    both.append(&one, &at, 1, 100).unwrap();
    let mut view = Scene3dView::new(Arc::new(both));
    let level = Plane::across([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]).unwrap();
    let (mut flat, mut harness) = (SectionView::default(), Harness::new());
    let mut block_at = |view: &Scene3dView, x: f64| {
        let content = Section {
            scene: view.data(),
            plane: &level,
            field: None,
            pins: &[],
        };
        harness.frame_only(|ui| {
            flat.show(ui, &content);
        });
        let probe = flat.probe_at(&content, level.project([x, 0.0, 2.0]));
        probe.map(|p| (p.mesh.unwrap().instance, p.name.to_string()))
    };
    assert_eq!(block_at(&view, 40.0), Some((1, "block".into())));
    let address = Arc::as_ptr(view.data());
    view.set_instance_pose(1, place(80.0)).unwrap();
    assert_eq!(Arc::as_ptr(view.data()), address, "it is changed in place");
    assert_eq!(block_at(&view, 40.0), None);
    assert_eq!(block_at(&view, 80.0), Some((1, "block".into())));
}

/// PV-FIELD-27.8
#[test]
fn a_pan_gives_egui_no_faces_again() {
    // Rings of 2000 holes through a plate.
    let mut plate = Mesh::new("plate", 0);
    let square =
        |x: f64, y: f64, half: f64| ring([[x - half, y - half, 0.0], [x + half, y + half, 0.0]]);
    let holes = (0..50_u8).flat_map(|i| (0..40_u8).map(move |k| (i, k)));
    let holes = holes.map(|(i, k)| square(f64::from(i) - 24.5, f64::from(k) - 19.5, 0.3));
    let rings: Vec<_> = std::iter::once(square(0.0, 0.0, 30.0))
        .chain(holes)
        .collect();
    plate.prism(&rings, 0.0, 1.6);
    let mut built = pcb_scene3d::Scene::default();
    built.meshes.push(plate);
    let gray = [0.7, 0.7, 0.7, 1.0];
    (built.materials).push(Material::from_srgb_f32("metal", gray, 0.9, 0.3));
    let data = Scene3dData::from_scene(&built, &Board::default(), &mut NoModels);
    let data = Arc::new(data);
    let level = Plane::across([0.0, 0.0, 0.8], [0.0, 0.0, 1.0]).unwrap();
    let (mut flat, mut harness) = (SectionView::default(), Harness::new());
    let content = Section {
        scene: &data,
        plane: &level,
        field: None,
        pins: &[],
    };
    for _ in 0..3 {
        let out = harness.output(|ui| {
            flat.show(ui, &content);
        });
        let shapes = || out.shapes.iter().map(|s| &s.shape);
        let vertices = shapes().map(|s| match s {
            egui::Shape::Mesh(mesh) => mesh.vertices.len(),
            _ => 0,
        });
        assert_eq!(vertices.sum::<usize>(), 0);
        let callbacks = shapes().filter(|s| matches!(s, egui::Shape::Callback(_)));
        assert_eq!(callbacks.count(), 1, "they are drawn from buffers");
        flat.camera.pan(egui::vec2(5.0, 3.0));
    }
    let inside = flat.probe_at(&content, [0.0, 0.0]).unwrap();
    assert!(inside.cut_face && &*inside.name == "plate");
    assert_eq!(flat.probe_at(&content, [0.5, 0.5]), None, "a hole");
}

/// PV-FIELD-5.4, PV-FIELD-24.4
#[test]
fn the_cut_face_of_a_body_with_a_field_is_probed_whatever_surrounds_it() {
    let data = Arc::new(scene());
    let block = data.mesh(named(&data, "block")).unwrap();
    let mut layer = ecad_egui::FieldLayer::new(&data, info(), scale());
    let place = Transform::new(block.transform.map(f64::from)).unwrap();
    let values: Vec<f32> = (block.positions())
        .map(|p| linear(place.point(p.map(f64::from))) as f32)
        .collect();
    layer
        .on_vertices(&data, block.id, Samples::new(values))
        .unwrap();
    let mut shown = Shown::new(Arc::clone(&data));
    shown.view.camera.preset(ViewPreset::Front);
    shown.view.set_fields(vec![Arc::new(layer)]);
    let front = Plane::across([0.0, 0.2, 0.0], [0.0, -1.0, 0.0]).unwrap();
    shown.view.clip = Some(Clip::new(front));
    let middle = [0.3, 0.2, 2.0];
    for around in [
        Surroundings::Solid,
        Surroundings::Hidden,
        Surroundings::Ghost(0.2),
        Surroundings::Ghost(1.0),
    ] {
        shown.view.surroundings = around;
        shown.frame();
        let at = shown.view.project(middle).unwrap();
        let probe = shown.view.probe_at(at).unwrap();
        assert!(probe.cut_face && probe.field.is_none(), "{around:?}");
        assert_eq!(probe.mesh, Some(block.id));
        assert!((probe.world[1] - 0.2).abs() < 1e-4);
    }
}

/// PV-FIELD-5.6
#[test]
fn a_probe_on_a_cut_face_is_read_again_only_while_the_face_is_there() {
    let mut data = Scene3dData::default();
    let place = Transform::new([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 3.0, 1.0, 0.0, 1.0,
    ])
    .unwrap();
    data.append(&scene(), &place, 1, 0).unwrap();
    let data = Arc::new(data);
    let mut shown = Shown::new(Arc::clone(&data));
    shown.view.camera.preset(ViewPreset::Front);
    let clip = |y: f64| Clip::new(Plane::across([0.0, y, 0.0], [0.0, -1.0, 0.0]).unwrap());
    shown.view.clip = Some(clip(1.2));
    shown.frame();
    let at = shown.view.project([3.4, 1.2, 2.0]).unwrap();
    let probe = shown.view.surface_at(at).unwrap();
    assert!(probe.cut_face, "{probe:?}");
    // The place in the body, not in its cut face.
    assert!(length(sub(place.point(probe.local), probe.world)) < 1e-6);
    let again = shown.view.read_again(&probe).unwrap();
    assert!(again.cut_face && length(sub(again.world, probe.world)) < 1e-6);
    assert_eq!(again.mesh, probe.mesh);
    for other in [Some(clip(1.5)), None] {
        shown.view.clip = other;
        shown.frame();
        assert_eq!(shown.view.read_again(&probe), None);
    }
}

/// PV-V3D-3.11
#[test]
fn a_click_on_the_cube_turns_the_view_gently() {
    let mut shown = Shown::new(Arc::new(scene()));
    shown.view.view_cube = Some(ViewCube::default());
    shown.frame();
    let start = shown.view.camera;
    let click = |shown: &mut Shown| {
        let at = shown.view.view_cube_position(CubePlace::FRONT).unwrap();
        shown.harness.click(at.x, at.y);
        shown.frame();
    };
    click(&mut shown);
    let mut pitches = vec![shown.view.camera.pitch];
    for _ in 0..40 {
        shown.frame();
        pitches.push(shown.view.camera.pitch);
    }
    assert_eq!((pitches[0], pitches[40]), (start.pitch, 0.0));
    let steps: Vec<_> = pitches.windows(2).map(|p| p[0] - p[1]).collect();
    let most = steps.iter().fold(0.0, |a: f32, b| a.max(*b));
    assert!(steps.iter().all(|s| *s >= 0.0), "{steps:?}");
    // Slow, fast in the middle, and slow again.
    assert!(steps[0] < most / 3.0 && most < 4.0, "{steps:?}");
    let last = steps.iter().rfind(|s| **s > 0.0).unwrap();
    assert!(*last < most / 3.0, "{steps:?}");

    // What the program does with the camera meanwhile counts.
    shown.view.camera = start;
    shown.frame();
    click(&mut shown);
    shown.frame();
    shown.view.camera.yaw = 12.0;
    let own = shown.view.camera;
    shown.settle();
    assert_eq!(shown.view.camera, own);
}

/// PV-FIELD-24.10: a view that no longer cuts holds nothing of a scene it no longer shows.
#[test]
fn a_view_forgets_the_scene_that_was_cut() {
    let old = scene();
    let held = Arc::clone(&old.meshes[0].vertices);
    let mut shown = Shown::new(Arc::new(old));
    let level = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
    shown.view.clip = Some(Clip::new(level));
    shown.frame();
    assert!(Arc::weak_count(&held) > 0);
    shown.view.clip = None;
    shown.frame();
    shown.view.set_data(Arc::new(scene()));
    shown.frame();
    assert_eq!(Arc::weak_count(&held), 0);
}

/// PV-FIELD-24.4: the file reader gives a solid with one painted face as two open meshes.
#[test]
fn a_solid_with_a_painted_face_shows_no_inside_when_it_is_cut() {
    let around = ring([[-10.0, -10.0, 0.0], [10.0, 10.0, 0.0]]);
    let (mut body, mut top) = (Mesh::new("step0", 0), Mesh::new("step1", 0));
    body.wall(&around, 0.0, 10.0, true);
    body.flat(std::slice::from_ref(&around), 0.0, false);
    top.flat(&[around], 10.0, true);
    let paint = |c| Material::from_srgb_f32("paint", c, 0.0, 0.5);
    let gray = paint([0.6, 0.6, 0.6, 1.0]);
    let data = Scene3dData::from_meshes([(body, gray), (top, paint([0.9, 0.1, 0.1, 1.0]))]);
    let data = Arc::new(data);
    let plane = Plane::across([0.0, 0.0, 5.0], [0.0, -1.0, 0.0]).unwrap();
    let mut shown = Shown::new(Arc::clone(&data));
    shown.view.camera.preset(ViewPreset::Front);
    shown.view.clip = Some(Clip::new(plane));
    shown.frame();
    let at = shown.view.project([1.0, 0.0, 6.0]).unwrap();
    let probe = shown.view.surface_at(at).unwrap();
    assert!(probe.cut_face && probe.world[1].abs() < 1e-6, "{probe:?}");
    assert_eq!(probe.mesh, Some(data.meshes[0].id));
    // The section view fills it too.
    let content = Section {
        scene: &data,
        plane: &plane,
        field: None,
        pins: &[],
    };
    let (mut flat, mut harness) = (SectionView::default(), Harness::new());
    harness.frame_only(|ui| {
        flat.show(ui, &content);
    });
    let probe = flat.probe_at(&content, plane.project([1.0, 0.0, 6.0]));
    assert!(probe.is_some_and(|p| p.cut_face));
}

/// PV-FIELD-26.11
#[test]
fn two_rows_of_section_controls_are_apart_and_speak_the_language_of_the_host() {
    let data = scene();
    let level = SectionPlane::default();
    assert_eq!(level.facing, Facing::Xy);
    let mut rows = [level; 2];
    let mut h = Harness::new();
    let mut show = |ui: &mut egui::Ui| {
        for row in &mut rows {
            section_controls(ui, row, &data, LengthUnit::Mm);
        }
    };
    h.frame_only(&mut show);
    let mut press = |h: &mut Harness, text: &str, nth: usize| {
        let shapes = h.shapes(&mut show);
        let found = shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                Some(t.visual_bounding_rect().center())
            }
            _ => None,
        });
        let at = found.collect::<Vec<_>>()[nth];
        h.click(at.x, at.y);
        h.frame_only(&mut show);
        h.frame_only(&mut show);
        fixture::written(&h.shapes(&mut show))
    };
    let open = press(&mut h, "XY", 0);
    assert_eq!(
        open.iter().filter(|t| *t == "Tilted").count(),
        1,
        "{open:?}"
    );
    ecad_egui::translate(&h.ctx, |word| fixture::bracketed(word));
    let texts = press(&mut h, "XZ", 0);
    let units = ["mm", "XY", "XZ", "X", "Y", "Z"];
    assert_eq!(fixture::untranslated(&texts, &units), [""; 0]);
    let texts = press(&mut h, "<Layer>", 0);
    assert!(
        texts.iter().any(|t| t.starts_with("<Top copper>")),
        "{texts:?}"
    );
    assert_eq!(rows.map(|r| r.facing), [Facing::Xz, Facing::Xy]);
}

/// PV-FIELD-27.11
#[test]
fn the_section_view_has_the_mouse_the_unit_and_the_words_of_the_host() {
    let data = Arc::new(scene());
    let plane = Plane::across([0.0, 0.0, 2.54], [0.0, 0.0, 1.0]).unwrap();
    let mut above = Shown::new(Arc::clone(&data));
    above.view.camera.preset(ViewPreset::Top);
    above.frame();
    let level = Plane::across([0.0, 0.0, 5.5], [0.0, 0.0, 1.0]).unwrap();
    let field = Arc::new(formula_on(&data, &level));
    above.view.set_field_planes(vec![field]);
    above.frame();
    let middle = above.view.project([0.0, 0.0, 5.5]).unwrap();
    let mut probe = above.view.probe_at(middle).unwrap();
    (probe.world, probe.reading) = ([0.0, 0.0, 2.54], Reading::None(Validity::Masked));
    let pins = [Pin {
        probe,
        label: String::new(),
    }];
    let section = Section {
        scene: &data,
        plane: &plane,
        field: None,
        pins: &pins,
    };
    let mut flat = SectionView::default();
    let mut h = Harness::new();
    let read = |h: &mut Harness, flat: &mut SectionView| {
        let shapes = h.shapes(|ui| {
            flat.show(ui, &section);
        });
        fixture::written(&shapes)
    };
    let texts = read(&mut h, &mut flat);
    let title = "z = 2.540 mm, seen from +Z";
    assert!(texts.iter().any(|t| t == title), "{texts:?}");
    flat.unit = LengthUnit::Mil;
    flat.look.translate = |word| format!("<{word}>").into();
    flat.navigation = NavigationScheme::SolidWorks;
    let texts = read(&mut h, &mut flat);
    assert!(
        texts.iter().any(|t| t == "z = 100.0 mil, <seen from> +Z"),
        "{texts:?}"
    );
    let units = ["mil", "X", "Y", "Z", "z"];
    assert_eq!(fixture::untranslated(&texts, &units), [""; 0]);
    assert!(
        texts.iter().any(|t| t.starts_with('<') && t.ends_with('>')),
        "the pin: {texts:?}"
    );

    // The left button of this scheme selects, and the middle one pans.
    let mut drag = |button| {
        let from = flat.camera.center;
        for (at, pressed) in [(400.0, Some(true)), (440.0, None), (440.0, Some(false))] {
            h.hover(at, 300.0);
            if let Some(pressed) = pressed {
                h.event(egui::Event::PointerButton {
                    pos: egui::pos2(at, 300.0),
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            read(&mut h, &mut flat);
        }
        let to = flat.camera.center;
        (to[0] - from[0]).hypot(to[1] - from[1]) > 0.0
    };
    assert!(!drag(egui::PointerButton::Primary));
    assert!(drag(egui::PointerButton::Middle));
    let scale = flat.camera.scale;
    h.event(egui::Event::Key {
        key: egui::Key::Plus,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    read(&mut h, &mut flat);
    assert!(flat.camera.scale > scale, "the keys of the other views");
}
