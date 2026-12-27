//! Every renderer covers the same area with the same polygon: triangles, SVG, the raster mask
//! and the 3D scene, compared with a plain winding count (PV-DRAW-3, PV-BRD-2.4).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::tess::Mesh2;
use ecad_draw::{Drawing, Pt};
use ecad_model::board::{Board, Graphic, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::Layer;
use ecad_raster::{Frame, FrameSpec, board_mask, layer_mask};
use ecad_svg::render_drawing;
use pcb_scene3d::{Scene, SceneOptions, build_scene};

const TOP: Layer = Layer::TOP_COPPER;

fn board() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![rect(-10.0, -10.0, 10.0, 10.0)],
        ..Board::default()
    }
}

fn ring(points: &[[f64; 2]]) -> Contour {
    let points: Vec<Point> = points.iter().map(|p| Point::from_mm(p[0], p[1])).collect();
    Contour::from_points(&points)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
    ring(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]])
}

fn reversed(c: &Contour) -> Contour {
    let mut points: Vec<Point> = c.flatten(1000.0);
    points.reverse();
    Contour::from_points(&points)
}

/// How often `c` winds around `at`.
fn winding(c: &Contour, at: Pt) -> i32 {
    let points = c.flatten(1000.0);
    let [x, y] = at.map(|v| f64::from(v) * 1e6);
    let next = points.iter().cycle().skip(1);
    let mut n = 0;
    for (a, b) in points.iter().zip(next) {
        let (ax, ay, bx, by) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64);
        if (ay <= y) == (by <= y) {
            continue;
        }
        if ax + (y - ay) / (by - ay) * (bx - ax) > x {
            n += if by > ay { 1 } else { -1 };
        }
    }
    n
}

fn covered(p: &Polygon, at: Pt) -> bool {
    winding(&p.outline, at) != 0 && p.holes.iter().all(|h| winding(h, at) == 0)
}

fn in_triangles(mut triangles: impl Iterator<Item = [Pt; 3]>, [x, y]: Pt) -> bool {
    triangles.any(|t| {
        let edge = |a: Pt, b: Pt| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        let d = [edge(t[0], t[1]), edge(t[1], t[2]), edge(t[2], t[0])];
        let area: f32 = d.iter().sum();
        area.abs() > 1e-8 && d.iter().all(|v| v * area.signum() >= 0.0)
    })
}

fn in_mesh(m: &Mesh2, at: Pt) -> bool {
    let corners = |t: &[u32; 3]| t.map(|i| m.positions[i as usize]);
    in_triangles(m.indices.as_chunks::<3>().0.iter().map(corners), at)
}

fn in_scene(scene: &Scene, name: &str, at: Pt) -> bool {
    scene.meshes.iter().filter(|m| m.name == name).any(|m| {
        let corners = |t: &[u32; 3]| {
            t.map(|i| {
                let [x, y, _] = m.positions[i as usize];
                [x, y]
            })
        };
        in_triangles(m.indices.as_chunks::<3>().0.iter().map(corners), at)
    })
}

/// Whether a filled path of an SVG text covers `at`, each path by the even-odd rule it names.
fn in_svg(svg: &str, at: Pt) -> bool {
    let mut paths = svg.split("<path d=\"").skip(1);
    paths.any(|p| {
        let (d, rest) = p.split_once('"').unwrap();
        let rest = rest.split_once('>').unwrap().0;
        if !rest.contains("fill=\"") {
            return false;
        }
        assert!(rest.contains("fill-rule=\"evenodd\""), "{rest}");
        let mut inside = false;
        for r in d.split('Z').filter(|r| !r.is_empty()) {
            let points: Vec<Pt> = r[1..]
                .split('L')
                .map(|p| {
                    let (x, y) = p.split_once(' ').unwrap();
                    [x.parse().unwrap(), -y.parse::<f32>().unwrap()]
                })
                .collect();
            for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
                if (a[1] <= at[1]) != (b[1] <= at[1])
                    && a[0] + (at[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) > at[0]
                {
                    inside = !inside;
                }
            }
        }
        inside
    })
}

/// Points that lie on no edge of the shapes below, all of whose coordinates are multiples of
/// 0.5 or on diagonals through them.
fn probes() -> impl Iterator<Item = Pt> {
    let steps = |k: i32| k as f32 * 0.7;
    (-16..=16).flat_map(move |i| (-16..=16).map(move |j| [steps(i) + 0.13, steps(j) + 0.29]))
}

fn shapes() -> Vec<(&'static str, Polygon)> {
    let bow_tie = |s: f64| ring(&[[-s, -s], [s, s], [s, -s], [-s, s]]);
    let square = || rect(-6.0, -6.0, 6.0, 6.0);
    let with = |outline, holes| Polygon { outline, holes };
    let overlapping = || vec![rect(-4.0, -4.0, 1.0, 1.0), rect(-1.0, -1.0, 4.0, 4.0)];
    vec![
        ("bow-tie", with(bow_tie(6.0), vec![])),
        (
            "bow-tie with a hole over its waist",
            with(bow_tie(6.0), vec![rect(-3.0, -1.0, 3.0, 1.0)]),
        ),
        ("overlapping holes", with(square(), overlapping())),
        (
            "overlapping holes that wind both ways",
            with(square(), {
                let mut h = overlapping();
                h[1] = reversed(&h[1]);
                h
            }),
        ),
        (
            "repeated hole",
            with(square(), vec![rect(-2.0, -2.0, 2.0, 2.0); 2]),
        ),
        (
            "hole in a hole",
            with(
                square(),
                vec![rect(-4.0, -4.0, 4.0, 4.0), rect(-1.0, -1.0, 1.0, 1.0)],
            ),
        ),
        (
            "hole outside the outline",
            with(square(), vec![rect(7.0, -2.0, 9.0, 2.0)]),
        ),
        (
            "hole across the outline",
            with(square(), vec![rect(4.0, -2.0, 9.0, 2.0)]),
        ),
        ("bow-tie hole", with(square(), vec![bow_tie(3.0)])),
        (
            "outline that covers a part twice",
            with(
                ring(&[
                    [-6.0, -6.0],
                    [6.0, -6.0],
                    [6.0, 3.0],
                    [-3.0, 3.0],
                    [-3.0, -3.0],
                    [3.0, -3.0],
                    [3.0, 6.0],
                    [-6.0, 6.0],
                ]),
                vec![],
            ),
        ),
    ]
}

fn zone(fill: Polygon) -> Zone {
    Zone {
        layer: TOP,
        net: None,
        outline: Contour::default(),
        holes: Vec::new(),
        fill: vec![fill],
        priority: 0,
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    }
}

fn graphic(p: Polygon) -> Graphic {
    Graphic {
        layer: TOP,
        shape: Shape::Polygon(p),
        stroke: Stroke {
            width: -1,
            ..Stroke::default()
        },
        filled: true,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    }
}

fn frame(b: &Board) -> Frame {
    let spec = FrameSpec {
        window: Some([-12.0, -12.0, 24.0, 24.0]),
        px_per_mm: Some(50.0),
        ..FrameSpec::default()
    };
    Frame::for_board(b, &spec).unwrap()
}

fn drawing(b: &Board) -> Drawing {
    board_drawing(b, &BoardOptions::default())
}

/// What covers a point: the triangles, the SVG, the mask and the scene.
type Covers<'a> = [(&'a str, Box<dyn Fn(Pt) -> bool + 'a>); 4];

fn agree(what: &str, covers: &Covers<'_>, want: impl Fn(Pt) -> bool) {
    let mut inside = 0;
    for at in probes() {
        let want = want(at);
        inside += usize::from(want);
        for (name, covers) in covers {
            assert_eq!(covers(at), want, "{what}: {name} at {at:?}");
        }
    }
    assert!(inside > 4, "{what}: {inside} points inside");
}

#[test]
fn all_renderers_cover_the_same_copper() {
    for (what, p) in shapes() {
        for kind in ["pour", "graphic"] {
            let mut b = board();
            if kind == "pour" {
                b.zones.push(zone(p.clone()));
            } else {
                b.graphics.push(graphic(p.clone()));
            }
            let d = drawing(&b);
            let key = TOP.key();
            let mesh = Mesh2::board_layer(d.layer(&key).unwrap());
            let svg = render_drawing(&d, &|l| l.key == key);
            let svg = svg.split_once("<g data-layer").unwrap().1;
            let frame = frame(&b);
            let mask = layer_mask(&b, &frame, TOP, None, None);
            let scene = build_scene(&b, &SceneOptions::default());
            let covers: Covers<'_> = [
                ("triangles", Box::new(|at| in_mesh(&mesh, at))),
                ("SVG", Box::new(|at| in_svg(svg, at))),
                ("mask", Box::new(|at| mask.at(&frame, at))),
                ("3D", Box::new(|at| in_scene(&scene, "copper_top", at))),
            ];
            agree(&format!("{what}, {kind}"), &covers, |at| covered(&p, at));
        }
    }
}

/// The board itself, whose cut-outs stand beside its outlines.
#[test]
fn all_renderers_cover_the_same_board() {
    let mut boards: Vec<(&str, Vec<Contour>, Vec<Contour>)> = shapes()
        .into_iter()
        .map(|(what, p)| (what, vec![p.outline], p.holes))
        // A second outline in the hole of the first is an island; a cut-out there is not.
        .filter(|(what, ..)| *what != "hole in a hole")
        .collect();
    boards.push((
        "island in a cut-out",
        vec![rect(-8.0, -8.0, 8.0, 8.0), rect(-2.0, -2.0, 2.0, 2.0)],
        vec![rect(-5.0, -5.0, 5.0, 5.0)],
    ));
    for (what, outlines, cutouts) in boards {
        let want = |at: Pt| {
            let on = |c: &Contour| winding(c, at) != 0;
            if what == "island in a cut-out" && on(&outlines[1]) {
                return true;
            }
            outlines.iter().any(on) && !cutouts.iter().any(on)
        };
        board_agrees(what, &outlines, &cutouts, want);
    }
}

/// A board inside a cut-out that no outline surrounds, as a panel drawn without its frame
/// gives, stays whole.
#[test]
fn a_board_inside_a_surrounding_cutout_stays() {
    let outline = rect(-4.0, -4.0, 4.0, 4.0);
    for (what, cutout) in [
        ("wider", rect(-7.0, -7.0, 7.0, 7.0)),
        (
            "wider, the other way",
            reversed(&rect(-7.0, -7.0, 7.0, 7.0)),
        ),
        ("a shared edge", rect(-7.0, -7.0, 4.0, 7.0)),
    ] {
        board_agrees(what, std::slice::from_ref(&outline), &[cutout], |at| {
            winding(&outline, at) != 0
        });
    }
    // One that is larger than the board but leaves a part of it outside still cuts it.
    let big = rect(-9.0, -9.0, 0.0, 9.0);
    board_agrees(
        "half",
        std::slice::from_ref(&outline),
        std::slice::from_ref(&big),
        |at| winding(&outline, at) != 0 && winding(&big, at) == 0,
    );
}

fn board_agrees(what: &str, outlines: &[Contour], cutouts: &[Contour], want: impl Fn(Pt) -> bool) {
    let b = Board {
        outlines: outlines.to_vec(),
        cutouts: cutouts.to_vec(),
        ..board()
    };
    let d = drawing(&b);
    let mut mesh = Mesh2::default();
    let (rings, color) = d.substrate.as_ref().unwrap();
    mesh.fill_even_odd(rings, *color);
    let svg = render_drawing(&d, &|_| false);
    let frame = frame(&b);
    let mask = board_mask(&b, &frame);
    let scene = build_scene(&b, &SceneOptions::default());
    let covers: Covers<'_> = [
        ("triangles", Box::new(|at| in_mesh(&mesh, at))),
        ("SVG", Box::new(|at| in_svg(&svg, at))),
        ("mask", Box::new(|at| mask.at(&frame, at))),
        ("3D", Box::new(|at| in_scene(&scene, "board_faces", at))),
    ];
    agree(what, &covers, want);
}
