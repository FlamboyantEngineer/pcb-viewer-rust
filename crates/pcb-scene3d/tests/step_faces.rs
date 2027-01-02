//! Single STEP faces of each kind of surface, by their area and box: where an outline is lost on its surface, the face
//! is torn, has a spike or is not there.
#![cfg(feature = "step")]

use std::f64::consts::{FRAC_PI_2, PI};
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "support/text.rs"]
mod text;
use text::parse;

type Point = [f64; 3];

const ORIGIN: Point = [0.0; 3];
const X: Point = [1.0, 0.0, 0.0];
const Y: Point = [0.0, 1.0, 0.0];
const Z: Point = [0.0, 0.0, 1.0];

/// An edge of a loop, and whether the loop runs along it.
type Side = (usize, bool);

/// The records of a file, each under the next number.
#[derive(Default)]
struct Records {
    text: String,
    count: usize,
    faces: Vec<usize>,
    vertices: Vec<(Point, usize)>,
}

impl Records {
    fn add(&mut self, record: &str) -> usize {
        self.count += 1;
        writeln!(self.text, "#{}={record};", self.count + 9).expect("a string takes all");
        self.count + 9
    }

    fn triple(&mut self, name: &str, [x, y, z]: Point) -> usize {
        self.add(&format!("{name}('',({x:.15},{y:.15},{z:.15}))"))
    }

    fn points(&mut self, points: &[Point]) -> String {
        let id = |p: &Point| format!("#{}", self.triple("CARTESIAN_POINT", *p));
        points.iter().map(id).collect::<Vec<_>>().join(",")
    }

    fn place(&mut self, origin: Point, axis: Point, reference: Point) -> usize {
        let origin = self.triple("CARTESIAN_POINT", origin);
        let axis = self.triple("DIRECTION", axis);
        let reference = self.triple("DIRECTION", reference);
        self.add(&format!(
            "AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{reference})"
        ))
    }

    fn circle(&mut self, origin: Point, axis: Point, reference: Point, radius: f64) -> usize {
        let place = self.place(origin, axis, reference);
        self.add(&format!("CIRCLE('',#{place},{radius:?})"))
    }

    fn line(&mut self, from: Point, to: Point) -> usize {
        let start = self.triple("CARTESIAN_POINT", from);
        let way = self.triple("DIRECTION", [0, 1, 2].map(|k| to[k] - from[k]));
        let vector = self.add(&format!("VECTOR('',#{way},1.)"));
        self.add(&format!("LINE('',#{start},#{vector})"))
    }

    /// One Bézier piece.
    fn spline(&mut self, points: &[Point]) -> usize {
        let (degree, order) = (points.len() - 1, points.len());
        let points = self.points(points);
        self.add(&format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',{degree},({points}),.UNSPECIFIED.,.F.,.F.,({order},{order}),(0.,1.),\
             .UNSPECIFIED.)"
        ))
    }

    fn vertex(&mut self, p: Point) -> usize {
        if let Some((_, id)) = self
            .vertices
            .iter()
            .find(|(q, _)| q.map(f64::to_bits) == p.map(f64::to_bits))
        {
            return *id;
        }
        let point = self.triple("CARTESIAN_POINT", p);
        let id = self.add(&format!("VERTEX_POINT('',#{point})"));
        self.vertices.push((p, id));
        id
    }

    fn edge(&mut self, curve: usize, from: Point, to: Point, is_along: bool) -> usize {
        let (from, to) = (self.vertex(from), self.vertex(to));
        let sense = if is_along { ".T." } else { ".F." };
        self.add(&format!("EDGE_CURVE('',#{from},#{to},#{curve},{sense})"))
    }

    /// The straight edge between two points.
    fn straight(&mut self, from: Point, to: Point) -> usize {
        let line = self.line(from, to);
        self.edge(line, from, to, true)
    }

    /// The surface of a curve turned around Z.
    fn turned(&mut self, profile: usize) -> usize {
        let start = self.triple("CARTESIAN_POINT", ORIGIN);
        let axis = self.triple("DIRECTION", Z);
        let axis = self.add(&format!("AXIS1_PLACEMENT('',#{start},#{axis})"));
        self.add(&format!("SURFACE_OF_REVOLUTION('',#{profile},#{axis})"))
    }

    /// A face with its loops counter-clockwise around the normal of the surface. The same face with the other normal
    /// has them the other way round.
    fn face(&mut self, surface: usize, is_along: bool, loops: &[&[Side]]) {
        let mut bounds = Vec::new();
        for sides in loops {
            let mut sides = sides.to_vec();
            if !is_along {
                sides.reverse();
            }
            let oriented = sides.iter().map(|(edge, way)| {
                let way = if *way == is_along { ".T." } else { ".F." };
                format!(
                    "#{}",
                    self.add(&format!("ORIENTED_EDGE('',*,*,#{edge},{way})"))
                )
            });
            let oriented = oriented.collect::<Vec<_>>().join(",");
            let whole = self.add(&format!("EDGE_LOOP('',({oriented}))"));
            bounds.push(format!(
                "#{}",
                self.add(&format!("FACE_BOUND('',#{whole},.T.)"))
            ));
        }
        let (bounds, sense) = (bounds.join(","), if is_along { ".T." } else { ".F." });
        let face = self.add(&format!("ADVANCED_FACE('',({bounds}),#{surface},{sense})"));
        self.faces.push(face);
    }

    /// A file with one open shell of the faces, in millimetres.
    fn file(&self) -> String {
        let faces: Vec<_> = self.faces.iter().map(|f| format!("#{f}")).collect();
        format!(
            "ISO-10303-21;HEADER;FILE_DESCRIPTION((''),'2;1');FILE_NAME('a','',(''),(''),'','','');\
             FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));ENDSEC;DATA;\n\
             #1=(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.));\n\
             #4=OPEN_SHELL('',({}));\n{}ENDSEC;END-ISO-10303-21;",
            faces.join(","),
            self.text
        )
    }

    fn seen(&self) -> Seen {
        let mut out = Seen {
            lo: [f64::INFINITY; 3],
            hi: [f64::NEG_INFINITY; 3],
            area: 0.0,
        };
        for mesh in &parse(&self.file()).unwrap_or_default().meshes {
            for corners in mesh.indices.as_chunks::<3>().0 {
                let [a, b, c] = corners.map(|i| mesh.positions[i as usize].map(f64::from));
                for p in [a, b, c] {
                    for k in 0..3 {
                        out.lo[k] = out.lo[k].min(p[k]);
                        out.hi[k] = out.hi[k].max(p[k]);
                    }
                }
                let side = |p: Point| [0, 1, 2].map(|k| p[k] - a[k]);
                let ([ux, uy, uz], [vx, vy, vz]) = (side(b), side(c));
                let across = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
                out.area += across.iter().map(|v| v * v).sum::<f64>().sqrt() / 2.0;
            }
        }
        out
    }
}

/// The area and the box of all triangles.
#[derive(Debug)]
struct Seen {
    lo: Point,
    hi: Point,
    area: f64,
}

impl Seen {
    /// Chords take a little off a round face.
    #[track_caller]
    fn assert_area(&self, what: &str, want: f64) {
        assert!(
            (self.area - want).abs() <= 0.02 * want,
            "{what}: {self:?}, not {want}"
        );
    }

    #[track_caller]
    fn assert_box(&self, what: &str, lo: Point, hi: Point) {
        let is_near = (0..3)
            .all(|k| (self.lo[k] - lo[k]).abs() <= 0.03 && (self.hi[k] - hi[k]).abs() <= 0.03);
        assert!(is_near, "{what}: {self:?}, not {lo:?} to {hi:?}");
    }
}

/// A point at a distance from the Z axis, a height and an angle in degrees.
fn round(radius: f64, height: f64, degrees: f64) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [radius * cos, radius * sin, height]
}

/// Where faces of 5 mm are on a line or a curve, from the point that it starts at. Its vector has a length of 1 mm.
const STARTS: [f64; 5] = [0.0, 2.0, 5.0, 20.0, -30.0];

/// PV-MOD-3.9: a straight line has no end, so a face on a swept one can be anywhere along it.
#[test]
fn a_swept_line_has_its_face_anywhere() {
    for is_along in [true, false] {
        for from in STARTS {
            let mut r = Records::default();
            let line = r.line(ORIGIN, X);
            let way = r.triple("DIRECTION", Y);
            let way = r.add(&format!("VECTOR('',#{way},1.)"));
            let surface = r.add(&format!("SURFACE_OF_LINEAR_EXTRUSION('',#{line},#{way})"));
            let (to, low, high) = (from + 5.0, from / 2.0, from / 2.0 + 3.0);
            let corners = [[from, low], [to, low], [to, high], [from, high]];
            let corners = corners.map(|[x, y]| [x, y, 0.0]);
            let sides: Vec<Side> = (0..4)
                .map(|k| (r.straight(corners[k], corners[(k + 1) % 4]), true))
                .collect();
            r.face(surface, is_along, &[&sides]);
            let what = format!("plate {from} {is_along}");
            let seen = r.seen();
            seen.assert_area(&what, 15.0);
            seen.assert_box(&what, corners[0], corners[2]);
        }
    }
}

/// PV-MOD-3.9: nor has one that is turned around an axis. The rims have a seam between them or not.
#[test]
fn a_turned_line_has_its_face_anywhere() {
    for (is_along, has_seam, slope) in [true, false]
        .into_iter()
        .flat_map(|a| [true, false].map(|b| (a, b)))
        .flat_map(|(a, b)| [0.0, 0.1].map(|slope| (a, b, slope)))
    {
        for from in STARTS {
            let mut r = Records::default();
            let at = |height: f64| [4.0 + slope * height, 0.0, height];
            let profile = r.line(at(0.0), at(1.0));
            let surface = r.turned(profile);
            let ends = [at(from), at(from + 5.0)];
            let rims = ends.map(|end| {
                let rim = r.circle([0.0, 0.0, end[2]], Z, X, end[0]);
                r.edge(rim, end, end, true)
            });
            // The line turned around Z goes up, so its surface looks away from the axis.
            if has_seam {
                let seam = r.straight(ends[0], ends[1]);
                let [low, high] = rims;
                let sides = [(low, true), (seam, true), (high, false), (seam, false)];
                r.face(surface, is_along, &[&sides]);
            } else {
                let [low, high] = rims;
                r.face(surface, is_along, &[&[(low, true)], &[(high, false)]]);
            }
            let what = format!("slope {slope}, {from} {is_along} {has_seam}");
            let length = 5.0 * (1.0 + slope * slope).sqrt();
            let seen = r.seen();
            seen.assert_area(&what, PI * (ends[0][0] + ends[1][0]) * length);
            let reach = ends[0][0].max(ends[1][0]);
            let (lo, hi) = ([-reach, -reach, from], [reach, reach, from + 5.0]);
            seen.assert_box(&what, lo, hi);
        }
    }
}

/// PV-MOD-3.10: a turned line that meets its axis is a cone or a disc. Its face ends there, wherever the line starts.
#[test]
fn a_turned_line_ends_on_its_axis() {
    // The height of a rim with a radius of 3 mm over the tip.
    for height in [5.0, 0.0] {
        for (from, way) in STARTS.into_iter().flat_map(|f| [(f, 1.0), (f, -1.0)]) {
            // Past the axis the same line has the other side of a disc.
            if height == 0.0 && (from < 0.0 || (from == 0.0 && way < 0.0)) {
                continue;
            }
            for (is_along, has_seam) in [(true, true), (true, false), (false, true), (false, false)]
            {
                let mut r = Records::default();
                let at = |part: f64| [3.0 * part, 0.0, height * part];
                let profile = r.line(at(from), at(from + way));
                let surface = r.turned(profile);
                let rim = r.circle([0.0, 0.0, height], Z, X, 3.0);
                let rim = (r.edge(rim, at(1.0), at(1.0), true), way < 0.0);
                if has_seam {
                    let seam = r.straight(at(0.0), at(1.0));
                    r.face(surface, is_along, &[&[(seam, true), rim, (seam, false)]]);
                } else {
                    r.face(surface, is_along, &[&[rim]]);
                }
                let what = format!("height {height}, {from} {way} {is_along} {has_seam}");
                let seen = r.seen();
                seen.assert_area(&what, PI * 3.0 * f64::hypot(3.0, height));
                seen.assert_box(&what, [-3.0, -3.0, 0.0], [3.0, 3.0, height]);
            }
        }
    }
}

/// PV-MOD-3.9: a parabola and a hyperbola have no end either. A strip of each, 2 mm wide, that is far out on its curve.
#[test]
fn an_open_conic_has_its_face_anywhere() {
    let parabola: fn(f64) -> Point = |t| [0.5 * t * t, t, 0.0];
    let hyperbola: fn(f64) -> Point = |t| [0.1 * t.cosh(), 0.1 * t.sinh(), 0.0];
    let curves = [
        ("PARABOLA('',#,0.5)", parabola, [-1.5, 1.5]),
        ("PARABOLA('',#,0.5)", parabola, [12.0, 15.0]),
        ("HYPERBOLA('',#,0.1,0.1)", hyperbola, [-1.5, 1.5]),
        ("HYPERBOLA('',#,0.1,0.1)", hyperbola, [-3.5, -2.0]),
    ];
    for is_along in [true, false] {
        for (record, at, [from, to]) in curves {
            let mut r = Records::default();
            let mut conic = |origin: Point| {
                let place = r.place(origin, Z, X);
                r.add(&record.replace('#', &format!("#{place}")))
            };
            let [low, high] = [conic(ORIGIN), conic([0.0, 0.0, 2.0])];
            let way = r.triple("DIRECTION", Z);
            let way = r.add(&format!("VECTOR('',#{way},1.)"));
            let surface = r.add(&format!("SURFACE_OF_LINEAR_EXTRUSION('',#{low},#{way})"));
            let up = |[x, y, _]: Point| [x, y, 2.0];
            let sides = [
                (r.edge(low, at(from), at(to), true), true),
                (r.straight(at(to), up(at(to))), true),
                (r.edge(high, up(at(from)), up(at(to)), true), false),
                (r.straight(at(from), up(at(from))), false),
            ];
            r.face(surface, is_along, &[&sides]);
            let step = |k: u32| at(from + (to - from) * f64::from(k) / 1000.0);
            let chord = |k: u32| {
                let ([ax, ay, _], [bx, by, _]) = (step(k), step(k + 1));
                (ax - bx).hypot(ay - by)
            };
            let length: f64 = (0..1000).map(chord).sum();
            let what = format!("{record} {from} {is_along}");
            r.seen().assert_area(&what, 2.0 * length);
        }
    }
}

/// PV-MOD-3.8: the spline of an edge goes on beyond both of its vertices, or runs through the start of a closed one.
#[test]
fn an_edge_takes_its_part_of_a_longer_curve() {
    // y = x (1 - x) from x = -1 to 2, over the straight side from 0 to 1.
    let hill = [[-1.0, -2.0, 0.0], [0.5, 2.5, 0.0], [2.0, -2.0, 0.0]];
    let back = [hill[2], hill[1], hill[0]];
    let square = [ORIGIN, X, [1.0, 1.0, 0.0], Y, ORIGIN];
    for is_face_along in [true, false] {
        for (curve, is_along) in [(hill, true), (back, false)] {
            for is_turned in [true, false] {
                let mut r = Records::default();
                let plane = r.place(ORIGIN, Z, X);
                let plane = r.add(&format!("PLANE('',#{plane})"));
                let curve = r.spline(&curve);
                // From the right to the left, or the other way with the loop against the edge.
                let top = if is_turned {
                    (r.edge(curve, X, ORIGIN, !is_along), true)
                } else {
                    (r.edge(curve, ORIGIN, X, is_along), false)
                };
                let base = r.straight(ORIGIN, X);
                r.face(plane, is_face_along, &[&[(base, true), top]]);
                let what = format!("{is_face_along} {is_along} {is_turned}");
                r.seen().assert_area(&what, 1.0 / 6.0);
            }
        }
        // From one corner through the start at the origin to the next corner but one.
        let mut r = Records::default();
        let plane = r.place(ORIGIN, Z, X);
        let plane = r.add(&format!("PLANE('',#{plane})"));
        let corners = r.points(&square);
        let curve = r.add(&format!("POLYLINE('',({corners}))"));
        let around = r.edge(curve, [1.0, 1.0, 0.0], X, true);
        let side = r.straight(X, [1.0, 1.0, 0.0]);
        r.face(plane, is_face_along, &[&[(around, true), (side, true)]]);
        r.seen().assert_area("through the start", 1.0);
    }
}

/// PV-MOD-3.8: a vertex that lies further off its curve than rounding takes it still ends the edge there, and not at the
/// end of the curve far beyond.
#[test]
fn an_edge_ends_next_to_a_vertex_off_its_curve() {
    for off in [-5e-4, 5e-4] {
        let mut r = Records::default();
        let plane = r.place(ORIGIN, Z, X);
        let plane = r.add(&format!("PLANE('',#{plane})"));
        // y = x (1 - x) from x = -1 to 2.
        let curve = r.spline(&[[-1.0, -2.0, 0.0], [0.5, 2.5, 0.0], [2.0, -2.0, 0.0]]);
        let (left, right) = ([0.45, 0.2475 + off, 0.0], [0.55, 0.2475 + off, 0.0]);
        let (low_left, low_right) = ([0.45, 0.0, 0.0], [0.55, 0.0, 0.0]);
        let sides = [
            (r.straight(low_left, low_right), true),
            (r.straight(low_right, right), true),
            (r.edge(curve, left, right, true), false),
            (r.straight(left, low_left), true),
        ];
        r.face(plane, true, &[&sides]);
        let seen = r.seen();
        seen.assert_area(&format!("{off}"), 0.1 * 0.2485);
        seen.assert_box(&format!("{off}"), low_left, [0.55, 0.25, 0.0]);
    }
}

/// The ring that a part of a circle makes around Z, with both of its rims and a seam. `middle` is the distance and the
/// height of the centre of the circle; its angles are in degrees from the direction away from the axis, upwards.
fn ring(middle: [f64; 2], radius: f64, angles: [f64; 2], is_along: bool) -> Records {
    let mut r = Records::default();
    // Turned around -Y, angles go from X to Z.
    let center = [middle[0], 0.0, middle[1]];
    let profile = r.circle(center, [0.0, -1.0, 0.0], X, radius);
    let (start, axis) = (
        r.triple("CARTESIAN_POINT", ORIGIN),
        r.triple("DIRECTION", Z),
    );
    let axis = r.add(&format!("AXIS1_PLACEMENT('',#{start},#{axis})"));
    let surface = r.add(&format!("SURFACE_OF_REVOLUTION('',#{profile},#{axis})"));
    let ends = angles.map(|degrees| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        [middle[0] + radius * cos, 0.0, middle[1] + radius * sin]
    });
    let rims = ends.map(|end| {
        let rim = r.circle([0.0, 0.0, end[2]], Z, X, end[0]);
        r.edge(rim, end, end, true)
    });
    let seam = r.circle(center, [0.0, -1.0, 0.0], X, radius);
    let seam = r.edge(seam, ends[0], ends[1], true);
    let sides = [
        (rims[0], true),
        (seam, true),
        (rims[1], false),
        (seam, false),
    ];
    r.face(surface, is_along, &[&sides]);
    r
}

/// The area of such a ring.
fn ring_area(middle: f64, radius: f64, angles: [f64; 2]) -> f64 {
    let [from, to] = angles.map(f64::to_radians);
    2.0 * PI * radius * (middle * (to - from) + radius * (to.sin() - from.sin()))
}

/// PV-MOD-3.9: a part of a circle, turned about an axis, far from the places where a search would start.
#[test]
fn a_turned_circle_keeps_its_face() {
    for is_along in [true, false] {
        for angles in [[208.0, 231.0], [20.0, 75.0], [95.0, 170.0], [280.0, 355.0]] {
            let seen = ring([3.0, 0.5], 1.0, angles, is_along).seen();
            let what = format!("{angles:?} {is_along}");
            seen.assert_area(&what, ring_area(3.0, 1.0, angles));
            let reach = angles.map(|a| 3.0 + a.to_radians().cos());
            let heights = angles.map(|a| 0.5 + a.to_radians().sin());
            // None of these parts goes over the top or the bottom of its circle.
            let reach = reach[0].max(reach[1]);
            let (low, high) = (heights[0].min(heights[1]), heights[0].max(heights[1]));
            seen.assert_box(&what, [-reach, -reach, low], [reach, reach, high]);
        }
    }
}

/// PV-MOD-3.17: the same rings with their outline the wrong way round, as some programs write them. The file then asks
/// for the other part of the tube, but the seam is not on that.
#[test]
fn a_ring_that_is_written_backwards_keeps_its_side() {
    let backwards = [
        "TOROIDAL_SURFACE",
        "SURFACE_OF_REVOLUTION",
        "CYLINDRICAL_SURFACE",
    ];
    for kind in backwards {
        for is_along in [true, false] {
            for is_backwards in [true, false] {
                // The outline starts at the seam, or at a rim.
                for first in 0..4 {
                    let mut r = Records::default();
                    let center = [3.0, 0.0, 0.5];
                    let (surface, ends) = if kind == "CYLINDRICAL_SURFACE" {
                        let place = r.place(ORIGIN, Z, X);
                        let pipe = r.add(&format!("{kind}('',#{place},4.)"));
                        (pipe, [[4.0, 0.0, 0.0], [4.0, 0.0, 1.5]])
                    } else {
                        let ends = [20_f64, 75.0].map(|degrees| {
                            let (sin, cos) = degrees.to_radians().sin_cos();
                            [3.0 + cos, 0.0, 0.5 + sin]
                        });
                        let surface = if kind == "TOROIDAL_SURFACE" {
                            let place = r.place([0.0, 0.0, 0.5], Z, X);
                            r.add(&format!("{kind}('',#{place},3.,1.)"))
                        } else {
                            let profile = r.circle(center, [0.0, -1.0, 0.0], X, 1.0);
                            r.turned(profile)
                        };
                        (surface, ends)
                    };
                    let rims = ends.map(|end| {
                        let rim = r.circle([0.0, 0.0, end[2]], Z, X, end[0]);
                        r.edge(rim, end, end, true)
                    });
                    let (seam, want) = if kind == "CYLINDRICAL_SURFACE" {
                        (r.straight(ends[0], ends[1]), 12.0 * PI)
                    } else {
                        let seam = r.circle(center, [0.0, -1.0, 0.0], X, 1.0);
                        let seam = r.edge(seam, ends[0], ends[1], true);
                        (seam, ring_area(3.0, 1.0, [20.0, 75.0]))
                    };
                    let mut sides = [
                        (rims[0], true),
                        (seam, true),
                        (rims[1], false),
                        (seam, false),
                    ];
                    if is_backwards {
                        sides.reverse();
                        sides = sides.map(|(edge, way)| (edge, !way));
                    }
                    sides.rotate_left(first);
                    r.face(surface, is_along, &[&sides]);
                    let what = format!("{kind} {is_along} {is_backwards} {first}");
                    r.seen().assert_area(&what, want);
                }
            }
        }
    }
}

/// PV-MOD-3.9: a nearly flat end that is turned from an arc of a very large circle. The circle crosses the axis.
#[test]
fn a_domed_end_of_a_large_arc_is_there() {
    let (arc, rims) = (227.8_f64, [4.75_f64, 0.525]);
    let angles = rims.map(|r| (r / arc).acos().to_degrees());
    for is_along in [true, false] {
        let seen = ring([0.0, -arc], arc, angles, is_along).seen();
        seen.assert_area("dome", ring_area(0.0, arc, angles));
        let heights = rims.map(|r| (arc * arc - r * r).sqrt() - arc);
        let [reach, _] = rims;
        let (lo, hi) = ([-reach, -reach, heights[0]], [reach, reach, heights[1]]);
        seen.assert_box("dome", lo, hi);
    }
}

/// PV-MOD-3.9: a tube of radius 0.7 that bends around an axis only 0.625 away, as some do. It runs through itself.
#[test]
fn a_bend_tighter_than_its_tube_is_drawn() {
    let (bend, tube) = (0.625_f64, 0.7_f64);
    for is_along in [true, false] {
        let mut r = Records::default();
        let profile = r.circle([bend, 0.0, 0.0], [0.0, -1.0, 0.0], X, tube);
        let (start, axis) = (
            r.triple("CARTESIAN_POINT", ORIGIN),
            r.triple("DIRECTION", Z),
        );
        let axis = r.add(&format!("AXIS1_PLACEMENT('',#{start},#{axis})"));
        let surface = r.add(&format!("SURFACE_OF_REVOLUTION('',#{profile},#{axis})"));
        let (from, to) = (round(bend + tube, 0.0, 0.0), round(bend + tube, 0.0, 90.0));
        let first = r.circle([bend, 0.0, 0.0], [0.0, -1.0, 0.0], X, tube);
        let first = r.edge(first, from, from, true);
        let last = r.circle([0.0, bend, 0.0], X, Y, tube);
        let last = r.edge(last, to, to, true);
        let seam = r.circle(ORIGIN, Z, X, bend + tube);
        let seam = r.edge(seam, from, to, true);
        let sides = [(seam, true), (last, true), (seam, false), (first, false)];
        r.face(surface, is_along, &[&sides]);
        // The distance from the axis is not below 0 on the other side of it.
        let cross = (-bend / tube).acos();
        let around = 2.0 * (bend * (2.0 * cross - PI) + 2.0 * tube * cross.sin());
        r.seen()
            .assert_area(&format!("{is_along}"), FRAC_PI_2 * tube * around);
    }
}

/// The part of a ball of radius 1 between two longitudes, from its equator to its pole.
fn wedge(is_along: bool, longitudes: [f64; 2], first: usize) -> Records {
    let mut r = Records::default();
    let place = r.place(ORIGIN, Z, X);
    let ball = r.add(&format!("SPHERICAL_SURFACE('',#{place},1.)"));
    let [from, to] = longitudes.map(|l| round(1.0, 0.0, l));
    let equator = r.circle(ORIGIN, Z, X, 1.0);
    let [up, down] = longitudes.map(|l| {
        // From the equator to the pole.
        let out = round(1.0, 0.0, l);
        let arc = r.circle(ORIGIN, round(1.0, 0.0, l - 90.0), out, 1.0);
        r.edge(arc, out, Z, true)
    });
    let equator = r.edge(equator, from, to, true);
    let mut sides = [(equator, true), (down, true), (up, false)];
    sides.rotate_left(first);
    r.face(ball, is_along, &[&sides]);
    r
}

/// PV-MOD-3.9: edges that meet in the pole of a sphere, where every longitude is the same point.
#[test]
fn a_face_ends_in_the_pole_of_its_sphere() {
    for is_along in [true, false] {
        for longitudes in [
            [0.0, 90.0],
            [20.0, 170.0],
            [30.0, 210.0],
            [100.0, 350.0],
            [300.0, 400.0],
        ] {
            for first in 0..3 {
                let seen = wedge(is_along, longitudes, first).seen();
                let what = format!("{is_along} {longitudes:?} {first}");
                let want = (longitudes[1] - longitudes[0]).to_radians();
                // Small chords of a small ball take off a little more.
                assert!(
                    (seen.area - want).abs() < 0.04 * want,
                    "{what}: {seen:?}, not {want}"
                );
                assert!(
                    seen.lo[2].abs() < 1e-6 && seen.hi[2] > 0.99,
                    "{what}: {seen:?}"
                );
            }
        }
    }
}

/// PV-MOD-3.9: a cap of a sphere that its file gives with a seam up to the pole.
#[test]
fn a_cap_with_a_seam_is_whole() {
    // As in the coating of a disc capacitor: the ball lies aside, and the outline starts in the pole.
    let (radius, center) = (1.625, [1.25, 0.625, 1.6]);
    let (axis, reference) = ([0.0, -1.0, 0.0], [-1.0, 0.0, 0.0]);
    let at = |out: f64, up: f64| [center[0] - out, center[1] - up, center[2]];
    for is_along in [true, false] {
        for (up, first) in [0.625, 1.3, -0.625]
            .into_iter()
            .flat_map(|up| [0, 1, 2].map(|k| (up, k)))
        {
            let mut r = Records::default();
            let place = r.place(center, axis, reference);
            let ball = r.add(&format!("SPHERICAL_SURFACE('',#{place},{radius:?})"));
            let out = f64::sqrt(radius * radius - up * up);
            let (start, pole) = (at(out, up), at(0.0, radius));
            let rim = r.circle(at(0.0, up), axis, reference, out);
            let rim = r.edge(rim, start, start, true);
            let seam = r.circle(center, Z, reference, radius);
            let seam = r.edge(seam, start, pole, true);
            let mut sides = [(rim, true), (seam, true), (seam, false)];
            sides.rotate_left(first);
            r.face(ball, is_along, &[&sides]);
            let seen = r.seen();
            let want = 2.0 * PI * radius * (radius - up);
            assert!(
                (seen.area - want).abs() < 0.04 * want,
                "{is_along} {up} {first}: {seen:?}, not {want}"
            );
            assert!(seen.lo[1] < -0.98, "{is_along} {up} {first}: {seen:?}");
        }
    }
}

/// PV-MOD-3.9: a whole ball, with an edge from pole to pole and back for its only outline.
#[test]
fn a_ball_with_a_seam_alone_is_whole() {
    for is_along in [true, false] {
        let mut r = Records::default();
        let center = [3.0, -5.75, 0.17];
        let place = r.place(center, Z, X);
        let ball = r.add(&format!("SPHERICAL_SURFACE('',#{place},0.5)"));
        let [low, high] = [-1.5, 1.5].map(|up| [center[0], center[1], center[2] + up]);
        let seam = r.circle(center, X, [0.0, 0.0, -1.0], 0.5);
        let seam = r.edge(seam, low, high, true);
        r.face(ball, is_along, &[&[(seam, true), (seam, false)]]);
        let (seen, want) = (r.seen(), PI);
        assert!(
            (seen.area - want).abs() < 0.05 * want,
            "{is_along}: {seen:?}, not {want}"
        );
    }
}

/// PV-MOD-3.9: a closed tube of a spline surface. Its first parameter starts again at the seam.
#[test]
fn a_tube_of_splines_is_whole() {
    // Three arcs of a cubic that make about a circle around Z. So thin a wire has few chords around it, each of which
    // turns far.
    const RADIUS: f64 = 0.11;
    let arm = 4.0 / 3.0 * (PI / 6.0).tan();
    let mut around = Vec::new();
    for k in 0..3 {
        let (from, to) = (
            round(RADIUS, 0.0, f64::from(k) * 120.0),
            round(RADIUS, 0.0, f64::from(k + 1) * 120.0),
        );
        around.push(from);
        around.push([from[0] - arm * from[1], from[1] + arm * from[0], 0.0]);
        around.push([to[0] + arm * to[1], to[1] - arm * to[0], 0.0]);
    }
    around.push(around[0]);
    let forms = [true, false]
        .into_iter()
        .flat_map(|a| (0..8).map(move |k| (a, k % 4, k < 4)));
    for (is_along, first, is_around_first) in forms {
        let mut r = Records::default();
        let high = around.iter().map(|p| [p[0], p[1], 5.0]).collect::<Vec<_>>();
        let rows: Vec<Vec<Point>> = if is_around_first {
            around
                .iter()
                .zip(&high)
                .map(|(a, b)| vec![*a, *b])
                .collect()
        } else {
            vec![around.clone(), high]
        };
        let rows = rows.iter().map(|row| format!("({})", r.points(row)));
        let rows = rows.collect::<Vec<_>>().join(",");
        let knots = if is_around_first {
            "(4,3,3,4),(2,2),(0.,1.,2.,3.),(0.,1.)"
        } else {
            "(2,2),(4,3,3,4),(0.,1.),(0.,1.,2.,3.)"
        };
        let degrees = if is_around_first { "3,1" } else { "1,3" };
        let surface = r.add(&format!(
            "B_SPLINE_SURFACE_WITH_KNOTS('',{degrees},({rows}),.UNSPECIFIED.,.F.,.F.,.F.,{knots},.UNSPECIFIED.)"
        ));
        let (low, high) = ([RADIUS, 0.0, 0.0], [RADIUS, 0.0, 5.0]);
        let rims = [low, high].map(|p| {
            let rim = r.circle([0.0, 0.0, p[2]], Z, X, RADIUS);
            r.edge(rim, p, p, true)
        });
        let seam = r.straight(low, high);
        let mut sides = vec![
            (rims[0], true),
            (seam, true),
            (rims[1], false),
            (seam, false),
        ];
        if !is_around_first {
            // The normal is the other one.
            sides.reverse();
            sides = sides.iter().map(|(edge, way)| (*edge, !way)).collect();
        }
        sides.rotate_left(first);
        r.face(surface, is_along, &[&sides]);
        let what = format!("{is_along} {first} {is_around_first}");
        let seen = r.seen();
        let want = 10.0 * PI * RADIUS;
        assert!(
            (seen.area - want).abs() < 0.05 * want,
            "{what}: {seen:?}, not {want}"
        );
        let (lo, hi) = ([-RADIUS, -RADIUS, 0.0], [RADIUS, RADIUS, 5.0]);
        seen.assert_box(&what, lo, hi);
    }
}

/// PV-MOD-3.9: a spline that ends a hair past its vertex, as rounding makes them, does not turn the outline back.
#[test]
fn a_hair_past_a_corner_tears_nothing() {
    for past in [-2e-7, 0.0, 2e-7] {
        for is_along in [true, false] {
            let mut r = Records::default();
            let place = r.place(ORIGIN, Z, X);
            let ball = r.add(&format!("SPHERICAL_SURFACE('',#{place},1.)"));
            // From the equator up to the latitude of 40 degrees, a sixth of a turn wide.
            let at = |around: f64, up: f64| {
                let (sin, cos) = up.to_radians().sin_cos();
                round(cos, sin, around)
            };
            let corners = [at(0.0, 0.0), at(60.0, 0.0), at(60.0, 40.0), at(0.0, 40.0)];
            let low = r.circle(ORIGIN, Z, X, 1.0);
            let low = r.edge(low, corners[0], corners[1], true);
            let out = round(1.0, 0.0, 60.0);
            let up = r.circle(ORIGIN, round(1.0, 0.0, -30.0), out, 1.0);
            let up = r.edge(up, corners[1], corners[2], true);
            let (sin, cos) = 40_f64.to_radians().sin_cos();
            let high = r.circle([0.0, 0.0, sin], Z, X, cos);
            let high = r.edge(high, corners[3], corners[2], true);
            // A cubic that is next to an arc of 40 degrees.
            let arm = 4.0 / 3.0 * (PI / 18.0).tan();
            let end = [1.0, 0.0, -past];
            let down = r.spline(&[
                corners[3],
                [cos + arm * sin, 0.0, sin - arm * cos],
                [1.0, 0.0, arm],
                end,
            ]);
            let down = r.edge(down, corners[3], corners[0], true);
            r.face(
                ball,
                is_along,
                &[&[(low, true), (up, true), (high, false), (down, true)]],
            );
            let what = format!("{past} {is_along}");
            r.seen().assert_area(&what, PI / 3.0 * sin);
        }
    }
}

/// PV-MOD-3.9: a spline surface that is next to nothing wide at one end keeps within its corners.
#[test]
fn a_thin_spline_face_has_no_spike() {
    let corners = [
        [3.0004, 2.2, 0.2],
        [3.2, 2.55, 1.8],
        [3.0, 2.2004, 0.2],
        [3.35, 2.4, 1.8],
    ];
    for is_along in [true, false] {
        let mut r = Records::default();
        let [a, b, c, d] = corners;
        let rows = [r.points(&[a, b]), r.points(&[c, d])];
        let surface = r.add(&format!(
            "B_SPLINE_SURFACE_WITH_KNOTS('',1,1,(({}),({})),.UNSPECIFIED.,.F.,.F.,.F.,(2,2),(2,2),(0.,0.25),(0.,1.),\
             .UNSPECIFIED.)",
            rows[0], rows[1]
        ));
        let sides = [(a, c), (c, d), (d, b), (b, a)];
        let sides = sides.map(|(from, to)| (r.straight(from, to), true));
        r.face(surface, is_along, &[&sides]);
        let seen = r.seen();
        let (lo, hi) = ([3.0, 2.2, 0.2], [3.35, 2.55, 1.8]);
        seen.assert_box(&format!("{is_along}"), lo, hi);
        seen.assert_area(&format!("{is_along}"), 0.175);
    }
}

/// PV-MOD-3.9: a spline surface that is lines between two curves, such as a thread, cut aslant. No triangle goes from one
/// end of it to the other.
#[test]
fn a_cut_spline_wall_follows_its_curve() {
    const HEIGHT: f64 = 0.2;
    // Next to half a circle of radius 2.
    let arm = 8.0 / 3.0;
    let low = [
        [2.0, 0.0, 0.0],
        [2.0, arm, 0.0],
        [-2.0, arm, 0.0],
        [-2.0, 0.0, 0.0],
    ];
    let lifted = |share: [f64; 4]| [0, 1, 2, 3].map(|i| [low[i][0], low[i][1], HEIGHT * share[i]]);
    let high = lifted([1.0; 4]);
    for is_across in [true, false] {
        for weights in ["", "1.", "2."] {
            let mut r = Records::default();
            let (size, lists) = if is_across {
                let pairs = [0, 1, 2, 3].map(|i| format!("({})", r.points(&[low[i], high[i]])));
                ("3,1", pairs.join(","))
            } else {
                let rows = [low, high].map(|row| format!("({})", r.points(&row)));
                ("1,3", rows.join(","))
            };
            let counts = if is_across {
                "(4,4),(2,2)"
            } else {
                "(2,2),(4,4)"
            };
            let knots = format!("{counts},(0.,1.),(0.,1.),.UNSPECIFIED.");
            let wall = if weights.is_empty() {
                format!(
                    "B_SPLINE_SURFACE_WITH_KNOTS('',{size},({lists}),.UNSPECIFIED.,.F.,.F.,.F.,{knots})"
                )
            } else {
                let rows = if is_across {
                    vec![format!("({weights},{weights})"); 4].join(",")
                } else {
                    vec![format!("({weights},{weights},{weights},{weights})"); 2].join(",")
                };
                format!(
                    "(BOUNDED_SURFACE() B_SPLINE_SURFACE({size},({lists}),.UNSPECIFIED.,.F.,.F.,.F.) \
                     B_SPLINE_SURFACE_WITH_KNOTS({knots}) GEOMETRIC_REPRESENTATION_ITEM() \
                     RATIONAL_B_SPLINE_SURFACE(({rows})) REPRESENTATION_ITEM('') SURFACE())"
                )
            };
            let wall = r.add(&wall);
            let (foot, slope) = (r.spline(&low), lifted([0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0]));
            let slope = r.spline(&slope);
            let sides = [
                (r.edge(foot, low[0], low[3], true), true),
                (r.straight(low[3], high[3]), true),
                (r.edge(slope, low[0], high[3], true), false),
            ];
            r.face(wall, !is_across, &[&sides]);
            let what = format!("{is_across} {weights}");
            r.seen().assert_area(&what, HEIGHT * PI);
        }
    }
}

/// PV-MOD-3.9: a long pipe with a window and few corners: no triangle goes through the inside.
#[test]
fn a_pipe_with_a_window_stays_round() {
    for is_along in [true, false] {
        let mut r = Records::default();
        let place = r.place(ORIGIN, Z, X);
        let pipe = r.add(&format!("CYLINDRICAL_SURFACE('',#{place},2.)"));
        let (low, high) = (round(2.0, 0.0, 180.0), round(2.0, 20.0, 180.0));
        let rims = [low, high].map(|p| {
            let rim = r.circle([0.0, 0.0, p[2]], Z, X, 2.0);
            r.edge(rim, p, p, true)
        });
        let seam = r.straight(low, high);
        let outer = [
            (rims[0], true),
            (seam, true),
            (rims[1], false),
            (seam, false),
        ];
        let at = [(-20.0, 9.0), (-20.0, 11.0), (20.0, 11.0), (20.0, 9.0)];
        let at = at.map(|(around, height)| round(2.0, height, around));
        let arcs = [9.0, 11.0].map(|height| r.circle([0.0, 0.0, height], Z, X, 2.0));
        let inner = [
            (r.straight(at[0], at[1]), true),
            (r.edge(arcs[1], at[1], at[2], true), true),
            (r.straight(at[2], at[3]), true),
            (r.edge(arcs[0], at[0], at[3], true), false),
        ];
        r.face(pipe, is_along, &[&outer, &inner]);
        let window = 2.0 * 2.0 * 40_f64.to_radians();
        let seen = r.seen();
        seen.assert_area(&format!("{is_along}"), 80.0 * PI - window);
        seen.assert_box(&format!("{is_along}"), [-2.0, -2.0, 0.0], [2.0, 2.0, 20.0]);
    }
}

/// PV-MOD-6.1: weights of both signs take a rational surface to infinity and back. The outline runs the wrong way
/// around, so that the mesher would close it along the ends of the surface.
#[test]
fn a_surface_that_goes_to_infinity_comes_to_an_end() {
    let mut r = Records::default();
    let corners = [X, [1.0, 1.0, 0.0], Y].map(|[x, y, _]| [[x, y, 0.0], [x, y, 1.0]]);
    let rows = corners.map(|row| format!("({})", r.points(&row))).join(",");
    let surface = r.add(&format!(
        "(BOUNDED_SURFACE() B_SPLINE_SURFACE(2,1,({rows}),.UNSPECIFIED.,.F.,.F.,.F.) \
         B_SPLINE_SURFACE_WITH_KNOTS((3,3),(2,2),(0.,1.),(0.,1.),.UNSPECIFIED.) GEOMETRIC_REPRESENTATION_ITEM() \
         RATIONAL_B_SPLINE_SURFACE(((1.,1.),(-2.,-2.),(1.,1.))) REPRESENTATION_ITEM('') SURFACE())"
    ));
    let [[a, b], _, [d, c]] = corners;
    for outline in [[a, b, c, d], [d, c, b, a]] {
        let sides = [0, 1, 2, 3].map(|k| (r.straight(outline[k], outline[(k + 1) % 4]), true));
        r.face(surface, true, &[&sides]);
    }
    // That it returns at all is the point. What it draws stays finite.
    let seen = r.seen();
    assert!(seen.area.is_finite(), "{seen:?}");
}

/// PV-MOD-6.1: a circle that is extruded within its own plane makes no tube, and the edges of one are not on it.
#[test]
fn edges_far_off_their_surface_come_to_an_end() {
    for axis in [X, Y, [0.6, 0.0, 0.8], [0.0, 1.0, 1e-9]] {
        for is_along in [true, false] {
            let mut r = wedge(true, [0.0, 90.0], 0);
            let whole = r.seen().area;
            let circle = r.circle(ORIGIN, axis, Z, 2.6);
            let way = r.triple("DIRECTION", Z);
            let vector = r.add(&format!("VECTOR('',#{way},1.)"));
            let surface = r.add(&format!(
                "SURFACE_OF_LINEAR_EXTRUSION('',#{circle},#{vector})"
            ));
            let (low, high) = ([2.6, 0.0, -1.0], [2.6, 0.0, -5.0]);
            let rims = [low, high].map(|p| {
                let rim = r.circle([0.0, 0.0, p[2]], Z, X, 2.6);
                r.edge(rim, p, p, true)
            });
            let seam = r.straight(low, high);
            let sides = [
                (rims[0], true),
                (seam, true),
                (rims[1], false),
                (seam, false),
            ];
            r.face(surface, is_along, &[&sides]);
            let seen = r.seen();
            assert!(
                seen.area >= whole - 1e-9 && seen.area < 1e4,
                "{axis:?}: {seen:?}"
            );
        }
    }
}

/// The panics of this process. Where panics end the program none may come, even if it would be caught.
static PANICS: AtomicUsize = AtomicUsize::new(0);

/// PV-MOD-6.1: numbers that no surface has leave out that face alone, and nothing panics on the way.
#[test]
fn odd_numbers_leave_out_their_face_alone() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICS.fetch_add(1, Ordering::Relaxed);
        before(info);
    }));
    let odd = [
        "0.", "-1.", "1.E-9", "1.E-7", "3.E-6", "1.E300", "1.E999", "-1.E-9",
    ];
    let kinds = [
        ("TOROIDAL_SURFACE", 2),
        ("SPHERICAL_SURFACE", 1),
        ("CYLINDRICAL_SURFACE", 1),
        ("CONICAL_SURFACE", 2),
    ];
    for (kind, count) in kinds {
        for (place, number) in (0..count).flat_map(|k| odd.map(|number| (k, number))) {
            let mut r = wedge(true, [0.0, 90.0], 0);
            let whole = r.seen().area;
            let mut numbers = vec!["1."; count];
            numbers[place] = number;
            let at = r.place(ORIGIN, Z, X);
            let surface = r.add(&format!("{kind}('',#{at},{})", numbers.join(",")));
            let rim = r.circle(ORIGIN, Z, X, 1.0);
            let rim = r.edge(rim, X, X, true);
            r.face(surface, true, &[&[(rim, true)]]);
            let area = r.seen().area;
            assert!(
                area >= whole - 1e-9,
                "{kind} {numbers:?}: {area}, not {whole}"
            );
            let is_radius = kind == "TOROIDAL_SURFACE" && matches!(number, "0." | "-1.");
            assert!(
                !is_radius || (area - whole).abs() < 1e-9,
                "{kind} {numbers:?}: {area}"
            );
            assert_eq!(PANICS.load(Ordering::Relaxed), 0, "{kind} {numbers:?}");
        }
    }
}
