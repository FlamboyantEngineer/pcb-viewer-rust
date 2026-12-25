//! Writes STEP files for tests and examples, face by face.

use std::collections::HashMap;
use std::fmt::Write as _;

/// Coordinates in millimetres.
pub const MM: &str = "(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.))";
/// Coordinates in centimetres.
pub const CM: &str = "(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.CENTI.,.METRE.))";

/// A point or a direction.
pub type P = [f64; 3];

/// Writes flat faces as one solid. A face is its loops, the outer one first and turning
/// counter-clockwise seen from outside, and its outward normal.
pub struct Solid {
    text: String,
    next: u64,
    vertices: HashMap<[i64; 3], u64>,
    edges: HashMap<(u64, u64), u64>,
    faces: Vec<u64>,
    /// The finished bodies.
    bodies: Vec<u64>,
    styled: Vec<u64>,
    /// Millimetres per unit, a power of ten or an inch.
    pub unit: &'static str,
}

impl Solid {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            next: 100,
            vertices: HashMap::new(),
            edges: HashMap::new(),
            faces: Vec::new(),
            bodies: Vec::new(),
            styled: Vec::new(),
            unit: MM,
        }
    }

    pub fn add(&mut self, entity: &str) -> u64 {
        self.next += 1;
        let _ = writeln!(self.text, "#{}={entity};", self.next);
        self.next
    }

    pub fn triple(&mut self, kind: &str, [x, y, z]: P) -> u64 {
        self.add(&format!("{kind}('',({x:?},{y:?},{z:?}))"))
    }

    pub fn vertex(&mut self, p: P) -> u64 {
        let key = p.map(|v| (v * 1000.0).round() as i64);
        if let Some(&v) = self.vertices.get(&key) {
            return v;
        }
        let point = self.triple("CARTESIAN_POINT", p);
        let v = self.add(&format!("VERTEX_POINT('',#{point})"));
        self.vertices.insert(key, v);
        v
    }

    pub fn edge(&mut self, a: P, b: P) -> u64 {
        let (va, vb) = (self.vertex(a), self.vertex(b));
        if let Some(&e) = self.edges.get(&(va, vb)) {
            return self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.T.)"));
        }
        if let Some(&e) = self.edges.get(&(vb, va)) {
            return self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.F.)"));
        }
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let length = d.iter().map(|v| v * v).sum::<f64>().sqrt();
        let (from, along) = (
            self.triple("CARTESIAN_POINT", a),
            self.triple("DIRECTION", d.map(|v| v / length)),
        );
        let vector = self.add(&format!("VECTOR('',#{along},1.)"));
        let line = self.add(&format!("LINE('',#{from},#{vector})"));
        let e = self.add(&format!("EDGE_CURVE('',#{va},#{vb},#{line},.T.)"));
        self.edges.insert((va, vb), e);
        self.add(&format!("ORIENTED_EDGE('',*,*,#{e},.T.)"))
    }

    pub fn face(&mut self, normal: P, loops: &[Vec<P>]) -> u64 {
        let loops: Vec<Outline> = loops.iter().cloned().map(Outline::Corners).collect();
        self.flat(normal, &loops)
    }

    /// A circle about +Z as an edge of its own; the same one again for the same place.
    fn circle(&mut self, [x, y, z]: P, r: f64) -> u64 {
        let v = self.vertex([x + r, y, z]);
        if let Some(&e) = self.edges.get(&(v, v)) {
            return e;
        }
        let frame = self.frame([x, y, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let circle = self.add(&format!("CIRCLE('',#{frame},{r:?})"));
        let e = self.add(&format!("EDGE_CURVE('',#{v},#{v},#{circle},.T.)"));
        self.edges.insert((v, v), e);
        e
    }

    pub fn frame(&mut self, origin: P, axis: P, across: P) -> u64 {
        let origin = self.triple("CARTESIAN_POINT", origin);
        let axis = self.triple("DIRECTION", axis);
        let across = self.triple("DIRECTION", across);
        self.add(&format!(
            "AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{across})"
        ))
    }

    /// The wall of an upright cylinder between two heights, outward or, for a hole, inward.
    pub fn wall(&mut self, [x, y]: [f64; 2], r: f64, [z0, z1]: [f64; 2], hole: bool) -> u64 {
        let (low, high) = (self.circle([x, y, z0], r), self.circle([x, y, z1], r));
        let up = self.edge([x + r, y, z0], [x + r, y, z1]);
        let down = self.edge([x + r, y, z1], [x + r, y, z0]);
        let low = self.add(&format!("ORIENTED_EDGE('',*,*,#{low},.T.)"));
        let high = self.add(&format!("ORIENTED_EDGE('',*,*,#{high},.F.)"));
        let around = self.add(&format!("EDGE_LOOP('',(#{low},#{up},#{high},#{down}))"));
        let sense = if hole { "F" } else { "T" };
        let bound = self.add(&format!("FACE_OUTER_BOUND('',#{around},.{sense}.)"));
        let frame = self.frame([x, y, z0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let surface = self.add(&format!("CYLINDRICAL_SURFACE('',#{frame},{r:?})"));
        let face = self.add(&format!(
            "ADVANCED_FACE('',(#{bound}),#{surface},.{sense}.)"
        ));
        self.faces.push(face);
        face
    }

    /// A flat face with straight and round outlines, the outer one first.
    pub fn flat(&mut self, normal: P, loops: &[Outline]) -> u64 {
        let mut bounds = Vec::new();
        let mut origin = [0.0; 3];
        for (i, outline) in loops.iter().enumerate() {
            let edges: Vec<String> = match outline {
                Outline::Corners(points) => {
                    if i == 0 {
                        origin = points[0];
                    }
                    (0..points.len())
                        .map(|k| self.edge(points[k], points[(k + 1) % points.len()]))
                        .map(|e| format!("#{e}"))
                        .collect()
                }
                Outline::Circle(centre, r, left) => {
                    if i == 0 {
                        origin = *centre;
                    }
                    let circle = self.circle(*centre, *r);
                    let sense = if *left { "T" } else { "F" };
                    let e = self.add(&format!("ORIENTED_EDGE('',*,*,#{circle},.{sense}.)"));
                    vec![format!("#{e}")]
                }
            };
            let around = self.add(&format!("EDGE_LOOP('',({}))", edges.join(",")));
            let kind = if i == 0 {
                "FACE_OUTER_BOUND"
            } else {
                "FACE_BOUND"
            };
            bounds.push(format!(
                "#{}",
                self.add(&format!("{kind}('',#{around},.T.)"))
            ));
        }
        let origin = self.triple("CARTESIAN_POINT", origin);
        let axis = self.triple("DIRECTION", normal);
        let across = self.triple("DIRECTION", [normal[1], normal[2], normal[0]]);
        let frame = self.add(&format!(
            "AXIS2_PLACEMENT_3D('',#{origin},#{axis},#{across})"
        ));
        let plane = self.add(&format!("PLANE('',#{frame})"));
        let face = format!("ADVANCED_FACE('',({}),#{plane},.T.)", bounds.join(","));
        let face = self.add(&face);
        self.faces.push(face);
        face
    }

    /// A flat face without a width that counts, between the straight edge from `a` to `b` and a
    /// curve that bows out to `middle`. The faces that come next take the curve for the edge.
    pub fn sliver(&mut self, normal: P, [a, b]: [P; 2], middle: P) -> u64 {
        let straight = self.edge(a, b);
        let ends = [self.vertex(a), self.vertex(b)];
        let points = [a, middle, b].map(|p| self.triple("CARTESIAN_POINT", p));
        let [p, q, r] = points;
        let curve = self.add(&format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',2,(#{p},#{q},#{r}),.UNSPECIFIED.,.F.,.F.,(3,3),(0.,1.),\
             .UNSPECIFIED.)"
        ));
        let [from, to] = ends;
        let bowed = self.add(&format!("EDGE_CURVE('',#{from},#{to},#{curve},.T.)"));
        self.edges.remove(&(to, from));
        self.edges.insert((from, to), bowed);
        let back = self.edge(b, a);
        let around = self.add(&format!("EDGE_LOOP('',(#{straight},#{back}))"));
        let bound = self.add(&format!("FACE_OUTER_BOUND('',#{around},.T.)"));
        let across = [0, 1, 2].map(|k| b[k] - a[k]);
        let frame = self.frame(a, normal, across);
        let plane = self.add(&format!("PLANE('',#{frame})"));
        let face = self.add(&format!("ADVANCED_FACE('',(#{bound}),#{plane},.T.)"));
        self.faces.push(face);
        face
    }

    /// Leaves out a face again, so that its place is a hole.
    pub fn forget(&mut self, face: u64) {
        self.faces.retain(|f| *f != face);
    }

    /// Makes a closed solid of the faces so far. The next body shares no edges with it.
    pub fn solid(&mut self, name: &str, color: Option<P>) -> u64 {
        self.body("CLOSED_SHELL", name, color)
    }

    /// The same with a void: the last `walls` faces, which look out of the room that they enclose.
    pub fn hollow(&mut self, name: &str, walls: usize) -> u64 {
        let void = self.faces.split_off(self.faces.len() - walls);
        let [outer, void] = [std::mem::take(&mut self.faces), void].map(|faces| {
            let faces: Vec<String> = faces.iter().map(|f| format!("#{f}")).collect();
            self.add(&format!("CLOSED_SHELL('',({}))", faces.join(",")))
        });
        let void = self.add(&format!("ORIENTED_CLOSED_SHELL('',*,#{void},.F.)"));
        let body = self.add(&format!("BREP_WITH_VOIDS('{name}',#{outer},(#{void}))"));
        self.bodies.push(body);
        body
    }

    /// The same as a surface model.
    pub fn surface(&mut self, name: &str, color: Option<P>) -> u64 {
        self.body("OPEN_SHELL", name, color)
    }

    fn body(&mut self, kind: &str, name: &str, color: Option<P>) -> u64 {
        let faces: Vec<String> = self.faces.drain(..).map(|f| format!("#{f}")).collect();
        self.vertices.clear();
        self.edges.clear();
        let shell = self.add(&format!("{kind}('',({}))", faces.join(",")));
        let body = if kind == "CLOSED_SHELL" {
            self.add(&format!("MANIFOLD_SOLID_BREP('{name}',#{shell})"))
        } else {
            self.add(&format!("SHELL_BASED_SURFACE_MODEL('{name}',(#{shell}))"))
        };
        self.bodies.push(body);
        if let Some(color) = color {
            self.color(body, color);
        }
        body
    }

    /// Colours a body or a face.
    pub fn color(&mut self, item: u64, color: P) {
        self.style("STYLED_ITEM", &format!("#{item}"), color);
    }

    /// Colours a face over the colour that was given last.
    pub fn color_over(&mut self, face: u64, color: P) {
        let base = self.styled.last().expect("a colour to go over");
        self.style(
            "OVER_RIDING_STYLED_ITEM",
            &format!("#{face},#{base}"),
            color,
        );
    }

    fn style(&mut self, kind: &str, of: &str, [r, g, b]: P) {
        let rgb = self.add(&format!("COLOUR_RGB('',{r:?},{g:?},{b:?})"));
        let fill = self.add(&format!("FILL_AREA_STYLE_COLOUR('',#{rgb})"));
        let fill = self.add(&format!("FILL_AREA_STYLE('',(#{fill}))"));
        let side = self.add(&format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
        let side = self.add(&format!("SURFACE_SIDE_STYLE('',(#{side}))"));
        let usage = self.add(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = self.add(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"));
        let item = self.add(&format!("{kind}('',(#{style}),{of})"));
        self.styled.push(item);
    }

    /// The file of the bodies made with [`Self::solid`] and [`Self::surface`]. With `places`, an
    /// assembly has them at each of these points, turned a quarter about Z.
    pub fn file(self, places: &[P]) -> String {
        let bodies = self.bodies.clone();
        self.assembly(&[(bodies, places.to_vec())])
    }

    /// The file of the bodies as an assembly with one part for each, at a point of its own and
    /// turned a quarter about Z.
    pub fn apart(self, places: &[P]) -> String {
        let bodies = self.bodies.iter().zip(places);
        let parts: Vec<_> = bodies.map(|(b, place)| (vec![*b], vec![*place])).collect();
        self.assembly(&parts)
    }

    /// Bodies by the part they are in, and the places of each part.
    fn assembly(mut self, parts: &[(Vec<u64>, Vec<P>)]) -> String {
        let list = |ids: &[u64]| {
            let ids: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
            ids.join(",")
        };
        let origin = self.frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let mut shapes = Vec::new();
        for (bodies, places) in parts {
            let bodies = list(bodies);
            let shape = self.add(&format!(
                "ADVANCED_BREP_SHAPE_REPRESENTATION('',({bodies},#{origin}),#2)"
            ));
            let mut frames = Vec::new();
            for place in places {
                frames.push(self.frame(*place, [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]));
            }
            shapes.push((shape, frames));
        }
        let all: Vec<u64> = shapes.iter().flat_map(|(_, f)| f).copied().collect();
        if !all.is_empty() {
            let context = self.add("APPLICATION_CONTEXT('')");
            let context = self.add(&format!("PRODUCT_DEFINITION_CONTEXT('',#{context},'')"));
            let product = |s: &mut Self, name: &str, shape: u64| {
                let product = s.add(&format!("PRODUCT('{name}','','',())"));
                let made = s.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
                let made = s.add(&format!("PRODUCT_DEFINITION('','',#{made},#{context})"));
                let of = s.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{made})"));
                s.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#{of},#{shape})"));
                made
            };
            let all = self.add(&format!("SHAPE_REPRESENTATION('',({}),#2)", list(&all)));
            let whole = product(&mut self, "whole", all);
            for (shape, frames) in &shapes {
                let part = product(&mut self, "part", *shape);
                for (i, frame) in frames.iter().enumerate() {
                    let to = self.add(&format!(
                        "ITEM_DEFINED_TRANSFORMATION('','',#{origin},#{frame})"
                    ));
                    let relation = self.add(&format!(
                        "(REPRESENTATION_RELATIONSHIP('','',#{shape},#{all}) \
                         REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{to}) \
                         SHAPE_REPRESENTATION_RELATIONSHIP())"
                    ));
                    let usage = self.add(&format!(
                        "NEXT_ASSEMBLY_USAGE_OCCURRENCE('','use {i}','',#{whole},#{part},$)"
                    ));
                    let of = self.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{usage})"));
                    self.add(&format!(
                        "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{relation},#{of})"
                    ));
                }
            }
        }
        if !self.styled.is_empty() {
            let styled = list(&self.styled);
            self.add(&format!(
                "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({styled}),#2)"
            ));
        }
        self.wrapped("")
    }

    /// The four sides of a box between two heights, outward or, for a pocket, inward.
    pub fn sides(&mut self, [x0, y0]: [f64; 2], [x1, y1]: [f64; 2], z: [f64; 2], pocket: bool) {
        let c = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let normals = [[0.0, -1.0], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]];
        for k in 0..4 {
            let (a, b, n) = (c[k], c[(k + 1) % 4], normals[k]);
            let mut quad = vec![
                [a[0], a[1], z[0]],
                [b[0], b[1], z[0]],
                [b[0], b[1], z[1]],
                [a[0], a[1], z[1]],
            ];
            let mut normal = [n[0], n[1], 0.0];
            if pocket {
                quad.reverse();
                normal = normal.map(|v| -v);
            }
            self.face(normal, &[quad]);
        }
    }

    pub fn step(mut self) -> String {
        let faces: Vec<String> = self.faces.iter().map(|f| format!("#{f}")).collect();
        let shell = self.add(&format!("CLOSED_SHELL('',({}))", faces.join(",")));
        let _ = writeln!(
            self.text,
            "#11=MANIFOLD_SOLID_BREP('it''s; a part',#{shell});"
        );
        self.wrapped("#12=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#11),#2);\n")
    }

    fn wrapped(&self, shape: &str) -> String {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('a','',(''),(''),'','','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n\
             #1={};\n\
             #2=(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#1)) REPRESENTATION_CONTEXT('',''));\n\
             /* a comment; with #3=THINGS(); in it */\n\
             {shape}{}ENDSEC;\nEND-ISO-10303-21;\n",
            self.unit, self.text
        )
    }
}

pub fn square([x0, y0]: [f64; 2], [x1, y1]: [f64; 2], z: f64) -> Vec<P> {
    vec![[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z]]
}

pub fn turned(mut points: Vec<P>) -> Vec<P> {
    points.reverse();
    points
}

/// An outline of a flat face.
pub enum Outline {
    /// Straight sides between corners.
    Corners(Vec<P>),
    /// A circle by its centre and radius, counter-clockwise seen from +Z when `true`.
    Circle(P, f64, bool),
}

const UP: P = [0.0, 0.0, 1.0];
const DOWN: P = [0.0, 0.0, -1.0];

/// The four walls and the floor of a block between two corners.
pub fn block(s: &mut Solid, [x0, y0, z0]: P, [x1, y1, z1]: P) {
    s.sides([x0, y0], [x1, y1], [z0, z1], false);
    s.face(DOWN, &[turned(square([x0, y0], [x1, y1], z0))]);
}

/// What a test wants to know about [`housing`].
pub struct Housing {
    /// The STEP file.
    pub step: String,
    /// The block.
    pub body: u64,
    /// The peg beside it.
    pub peg: u64,
    /// Its flat face at x = 20, which is missing when asked for.
    pub side: u64,
    /// The wall of its round hole.
    pub hole: u64,
}

/// A block of 20 x 14 x 6 mm with a round hole of 4 mm through it, and a peg beside it. Without its
/// side the block is a solid with a hole in its shell, next to an opening made on purpose.
pub fn housing(is_whole: bool, places: &[P]) -> Housing {
    let mut s = Solid::new();
    let (z0, z1) = (0.0, 6.0);
    let (a, b) = ([0.0, 0.0], [20.0, 14.0]);
    let centre = [15.0, 7.0];
    s.sides(a, b, [z0, z1], false);
    let side = s.faces[1];
    let at = |z: f64| [centre[0], centre[1], z];
    s.flat(
        UP,
        &[
            Outline::Corners(square(a, b, z1)),
            Outline::Circle(at(z1), 2.0, false),
        ],
    );
    s.flat(
        DOWN,
        &[
            Outline::Corners(turned(square(a, b, z0))),
            Outline::Circle(at(z0), 2.0, true),
        ],
    );
    let hole = s.wall(centre, 2.0, [z0, z1], true);
    if !is_whole {
        s.forget(side);
    }
    let body = s.solid("housing", Some([0.2, 0.3, 0.4]));
    block(&mut s, [30.0, 0.0, 0.0], [32.0, 2.0, 5.0]);
    s.face(UP, &[square([30.0, 0.0], [32.0, 2.0], 5.0)]);
    let peg = s.solid("peg", Some([0.8, 0.7, 0.1]));
    Housing {
        step: s.file(places),
        body,
        peg,
        side,
        hole,
    }
}

/// What a test wants to know about [`sealed`].
pub struct Sealed {
    /// The STEP file.
    pub step: String,
    /// The one solid.
    pub body: u64,
    /// The top of the seal.
    pub seal: u64,
    /// The floor of the metal.
    pub floor: u64,
}

/// A metal plate of 30 x 20 x 4 mm with a rubber seal of 1.5 mm around its middle, exported as one
/// solid. The plate has 2400 mm³, the seal 324.
pub fn sealed() -> Sealed {
    let mut s = Solid::new();
    let (outer, inner) = (([2.0, 2.0], [28.0, 18.0]), ([5.0, 5.0], [25.0, 15.0]));
    block(&mut s, [0.0; 3], [30.0, 20.0, 4.0]);
    let floor = s.faces[4];
    s.face(
        UP,
        &[
            square([0.0, 0.0], [30.0, 20.0], 4.0),
            turned(square(outer.0, outer.1, 4.0)),
        ],
    );
    s.face(UP, &[square(inner.0, inner.1, 4.0)]);
    s.sides(outer.0, outer.1, [4.0, 5.5], false);
    s.sides(inner.0, inner.1, [4.0, 5.5], true);
    let seal = s.face(
        UP,
        &[
            square(outer.0, outer.1, 5.5),
            turned(square(inner.0, inner.1, 5.5)),
        ],
    );
    let body = s.solid("sealed plate", Some([0.6, 0.6, 0.65]));
    Sealed {
        step: s.file(&[]),
        body,
        seal,
        floor,
    }
}

impl Default for Solid {
    fn default() -> Self {
        Self::new()
    }
}
