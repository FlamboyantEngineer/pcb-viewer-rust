//! Writes shells as a STEP file (AP214, or AP242 where it is asked for): closed ones as solids, the others as surface models.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::Vec3;
use super::curve::Curve;
use super::entities::Face;
use super::sew::{Edge, Shell};
use super::spline::{Knots, Weighted, is_same, plain};
use super::surface::Surface;
use crate::export::Protocol;
use crate::math::{cross, length, normalize};
use crate::step::source::Frame;
use crate::step::text::{exact, string};

/// Items on a line, which a STEP file keeps short.
const ROW: usize = 12;

/// What the file says is one body.
pub(crate) struct Body {
    pub name: String,
    pub outer: Part,
    pub voids: Vec<Part>,
}

/// A shell and whether all of its faces have to be turned over.
pub(crate) struct Part {
    pub shell: Shell,
    pub is_inside_out: bool,
}

/// The product that [`write`] adds.
pub(crate) struct Written {
    /// Its `PRODUCT_DEFINITION`.
    pub definition: u64,
    /// Its first representation. `None` without bodies.
    pub shape: Option<u64>,
    /// Which part each `ADVANCED_FACE` belongs to, by its place among the parts of all bodies.
    pub parts: HashMap<u64, usize>,
}

/// The entities of a STEP file that is being made, numbered in their order.
#[derive(Debug, Default)]
pub(crate) struct Entities {
    pub text: String,
    /// The highest id.
    pub last: u64,
    /// What it is written for.
    pub protocol: Protocol,
}

impl Entities {
    pub(crate) fn add(&mut self, entity: &str) -> u64 {
        self.last += 1;
        self.write(self.last, entity);
        self.last
    }

    /// An entity with an id that its caller has counted in [`Self::last`].
    pub(crate) fn write(&mut self, id: u64, entity: &str) {
        let _ = writeln!(self.text, "#{id}={entity};");
    }

    /// What the products of the file are described by.
    pub(crate) fn application(&mut self) -> u64 {
        let (name, schema, year) = self.protocol.context();
        let app = self.add(&format!("APPLICATION_CONTEXT('{name}')"));
        self.add(&format!(
            "APPLICATION_PROTOCOL_DEFINITION('international standard','{schema}',{year},#{app})"
        ));
        app
    }

    /// The context of shapes in millimetres and radians.
    pub(crate) fn shape_context(&mut self) -> u64 {
        let mm = self.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let radian = self.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
        let steradian = self.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
        let near = self.add(&format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-03),#{mm},'distance_accuracy_value','')"
        ));
        self.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{near}))\
             GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{radian},#{steradian}))REPRESENTATION_CONTEXT('',''))"
        ))
    }

    /// The file. `about` says what it is.
    pub(crate) fn file(self, name: &str, about: &str) -> String {
        let head = format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(({}),'2;1');\n\
             FILE_NAME({},'1970-01-01T00:00:00',(''),(''),'pcb-scene3d','pcb-scene3d','');\n\
             FILE_SCHEMA(('{}'));\nENDSEC;\nDATA;\n",
            quoted(about),
            quoted(name),
            self.protocol.schema()
        );
        // In place, for a board with all its copper takes hundreds of megabytes.
        let mut text = self.text;
        text.insert_str(0, &head);
        text.push_str("ENDSEC;\nEND-ISO-10303-21;\n");
        text
    }
}

struct Writer<'a> {
    out: &'a mut Entities,
    styles: HashMap<[u32; 3], u64>,
    /// The points, directions and so on that stand in the file already.
    known: HashMap<String, u64>,
}

pub(crate) fn real(v: f64) -> String {
    // Beyond this a millimetre means nothing, and rounding makes zeros of what should be some.
    exact((v * 1e11).round() / 1e11 + 0.0)
}

fn joined(items: impl Iterator<Item = String>) -> String {
    let mut out = String::new();
    for (i, item) in items.enumerate() {
        if i > 0 {
            out.push_str(if i % ROW == 0 { ",\n" } else { "," });
        }
        out.push_str(&item);
    }
    out
}

pub(crate) fn refs(ids: &[u64]) -> String {
    joined(ids.iter().map(|id| format!("#{id}")))
}

/// Text between quotes, without control characters.
pub(crate) fn quoted(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("'{}'", string(&text))
}

fn flag(v: bool) -> &'static str {
    if v { ".T." } else { ".F." }
}

impl Writer<'_> {
    fn add(&mut self, entity: &str) -> u64 {
        self.out.add(entity)
    }

    /// An entity that others can share.
    fn shared(&mut self, entity: String) -> u64 {
        if let Some(id) = self.known.get(&entity) {
            return *id;
        }
        let id = self.add(&entity);
        self.known.insert(entity, id);
        id
    }

    fn point(&mut self, p: Vec3) -> u64 {
        let [x, y, z] = p.map(real);
        self.shared(format!("CARTESIAN_POINT('',({x},{y},{z}))"))
    }

    fn direction(&mut self, d: Vec3) -> u64 {
        let [x, y, z] = d.map(real);
        self.shared(format!("DIRECTION('',({x},{y},{z}))"))
    }

    fn placement(&mut self, origin: Vec3, axis: Vec3, reference: Vec3) -> u64 {
        let (p, z) = (self.point(origin), self.direction(axis));
        let x = self.direction(reference);
        self.shared(format!("AXIS2_PLACEMENT_3D('',#{p},#{z},#{x})"))
    }

    fn frame(&mut self, f: &Frame) -> u64 {
        self.placement(f.origin, f.axis, f.reference)
    }

    fn line(&mut self, [a, b]: [Vec3; 2]) -> u64 {
        let along = crate::math::sub(b, a);
        let (p, d) = (self.point(a), self.direction(normalize(along)));
        let v = self.add(&format!("VECTOR('',#{d},{})", real(length(along))));
        self.add(&format!("LINE('',#{p},#{v})"))
    }

    fn curve(&mut self, curve: &Curve) -> u64 {
        match curve {
            Curve::Line(ends) => self.line(*ends),
            Curve::Arc(a) => {
                let axis = normalize(cross(a.x, a.y));
                if let Some(radius) = a.radius() {
                    let place = self.placement(a.center, axis, normalize(a.x));
                    return self.add(&format!("CIRCLE('',#{place},{})", real(radius)));
                }
                let place = self.placement(a.center, axis, normalize(a.x));
                let (p, q) = (real(length(a.x)), real(length(a.y)));
                self.add(&format!("ELLIPSE('',#{place},{p},{q})"))
            }
            Curve::Spline(s) => {
                let points: Vec<u64> = s.points.iter().map(|p| self.point(plain(*p))).collect();
                let (degree, list) = (s.knots.degree, refs(&points));
                let [counts, knots] = knots(&s.knots);
                let shape = format!("{degree},({list}),.UNSPECIFIED.,.F.,.F.");
                if !is_rational(s.points.iter()) {
                    return self.add(&format!(
                        "B_SPLINE_CURVE_WITH_KNOTS('',{shape},{counts},{knots},.UNSPECIFIED.)"
                    ));
                }
                let weights = joined(s.points.iter().map(|p| exact(p[3])));
                self.add(&format!(
                    "(BOUNDED_CURVE()B_SPLINE_CURVE({shape})\
                     B_SPLINE_CURVE_WITH_KNOTS({counts},{knots},.UNSPECIFIED.)CURVE()\
                     GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE(({weights}))\
                     REPRESENTATION_ITEM(''))"
                ))
            }
        }
    }

    fn surface(&mut self, surface: &Surface) -> u64 {
        match surface {
            Surface::Plane(f) => {
                let place = self.frame(f);
                self.add(&format!("PLANE('',#{place})"))
            }
            Surface::Cylinder { frame, radius } => {
                let place = self.frame(frame);
                self.add(&format!(
                    "CYLINDRICAL_SURFACE('',#{place},{})",
                    real(*radius)
                ))
            }
            Surface::Cone {
                frame,
                radius,
                half_angle,
            } => {
                let place = self.frame(frame);
                let (r, angle) = (real(*radius), exact(*half_angle));
                self.add(&format!("CONICAL_SURFACE('',#{place},{r},{angle})"))
            }
            Surface::Sphere { frame, radius } => {
                let place = self.frame(frame);
                self.add(&format!("SPHERICAL_SURFACE('',#{place},{})", real(*radius)))
            }
            Surface::Torus {
                frame,
                major,
                minor,
            } => {
                let place = self.frame(frame);
                let (a, b) = (real(*major), real(*minor));
                self.add(&format!("TOROIDAL_SURFACE('',#{place},{a},{b})"))
            }
            Surface::Revolved { frame, curve } => {
                let curve = self.curve(curve);
                let (p, d) = (self.point(frame.origin), self.direction(frame.axis));
                let axis = self.add(&format!("AXIS1_PLACEMENT('',#{p},#{d})"));
                self.add(&format!("SURFACE_OF_REVOLUTION('',#{curve},#{axis})"))
            }
            Surface::Spline(s) => {
                let mut rows = Vec::with_capacity(s.rows.len());
                for row in &s.rows {
                    let points: Vec<u64> = row.iter().map(|p| self.point(plain(*p))).collect();
                    rows.push(format!("({})", refs(&points)));
                }
                let [us, u] = knots(&s.u);
                let [vs, v] = knots(&s.v);
                let shape = format!(
                    "{},{},({}),.UNSPECIFIED.,.F.,.F.,.F.",
                    s.u.degree,
                    s.v.degree,
                    rows.join(",\n")
                );
                let knots = format!("{us},{vs},{u},{v},.UNSPECIFIED.");
                if !is_rational(s.rows.iter().flatten()) {
                    return self.add(&format!("B_SPLINE_SURFACE_WITH_KNOTS('',{shape},{knots})"));
                }
                let weights = s.rows.iter().map(|row| {
                    let row = joined(row.iter().map(|p| exact(p[3])));
                    format!("({row})")
                });
                let weights: Vec<String> = weights.collect();
                self.add(&format!(
                    "(BOUNDED_SURFACE()B_SPLINE_SURFACE({shape})\
                     B_SPLINE_SURFACE_WITH_KNOTS({knots})GEOMETRIC_REPRESENTATION_ITEM()\
                     RATIONAL_B_SPLINE_SURFACE(({}))REPRESENTATION_ITEM('')SURFACE())",
                    weights.join(",\n")
                ))
            }
        }
    }

    /// Writes a shell. Gives its id and those of its faces.
    fn shell(&mut self, part: &Part, faces: &[Face]) -> (u64, Vec<(u64, usize)>) {
        let shell = &part.shell;
        let mut corners = Vec::with_capacity(shell.vertices.len());
        for p in &shell.vertices {
            let p = self.point(*p);
            corners.push(self.add(&format!("VERTEX_POINT('',#{p})")));
        }
        let mut edges = Vec::with_capacity(shell.edges.len());
        for Edge { curve, ends } in &shell.edges {
            let points = ends.map(|v| shell.vertices[v]);
            let curve = self.curve(&met(curve, points));
            let [a, b] = ends.map(|v| corners[v]);
            edges.push(self.add(&format!("EDGE_CURVE('',#{a},#{b},#{curve},.T.)")));
        }
        let mut out = Vec::with_capacity(shell.faces.len());
        for own in &shell.faces {
            let is_turned = own.is_turned != part.is_inside_out;
            let mut bounds = Vec::new();
            for (i, edge_loop) in own.loops.iter().enumerate() {
                let mut around = Vec::with_capacity(edge_loop.len());
                for (edge, is_along) in edge_loop {
                    let sense = flag(*is_along);
                    around.push(
                        self.add(&format!("ORIENTED_EDGE('',*,*,#{},{sense})", edges[*edge])),
                    );
                }
                let made = self.add(&format!("EDGE_LOOP('',({}))", refs(&around)));
                let kind = if i == 0 {
                    "FACE_OUTER_BOUND"
                } else {
                    "FACE_BOUND"
                };
                bounds.push(self.add(&format!("{kind}('',#{made},{})", flag(!is_turned))));
            }
            let surface = self.surface(&faces[own.face].surface.surface);
            let face = self.add(&format!(
                "ADVANCED_FACE('',({}),#{surface},{})",
                refs(&bounds),
                flag(!is_turned)
            ));
            out.push((face, own.face));
        }
        let ids: Vec<u64> = out.iter().map(|(id, _)| *id).collect();
        let kind = if shell.is_closed {
            "CLOSED_SHELL"
        } else {
            "OPEN_SHELL"
        };
        (self.add(&format!("{kind}('',({}))", refs(&ids))), out)
    }

    fn style(&mut self, color: [f32; 3]) -> u64 {
        let key = color.map(f32::to_bits);
        if let Some(style) = self.styles.get(&key) {
            return *style;
        }
        let [r, g, b] = color.map(|v| real((f64::from(v) * 1e6).round() / 1e6));
        let color = self.add(&format!("COLOUR_RGB('',{r},{g},{b})"));
        let fill = self.add(&format!("FILL_AREA_STYLE_COLOUR('',#{color})"));
        let fill = self.add(&format!("FILL_AREA_STYLE('',(#{fill}))"));
        let fill = self.add(&format!("SURFACE_STYLE_FILL_AREA(#{fill})"));
        let side = self.add(&format!("SURFACE_SIDE_STYLE('',(#{fill}))"));
        let usage = self.add(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{side})"));
        let style = self.add(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{usage}))"));
        self.styles.insert(key, style);
        style
    }
}

/// A curve that ends in the vertices of its edge. The ends of a circle may stay as far off as sewing
/// allows.
fn met(curve: &Curve, [a, b]: [Vec3; 2]) -> Curve {
    match curve {
        Curve::Line(_) => Curve::Line([a, b]),
        Curve::Arc(_) => curve.clone(),
        Curve::Spline(s) => {
            let mut s = s.clone();
            let place = |p: Vec3, w: f64| super::spline::weighted(p, w);
            if let [first, .., last] = s.points.as_mut_slice() {
                *first = place(a, first[3]);
                *last = place(b, last[3]);
            }
            Curve::Spline(s)
        }
    }
}

fn is_rational<'a>(mut points: impl Iterator<Item = &'a Weighted>) -> bool {
    points.any(|p| (p[3] - 1.0).abs() > 1e-12)
}

/// How often each knot counts, and the knots.
fn knots(k: &Knots) -> [String; 2] {
    let same: Vec<&[f64]> = k.knots.chunk_by(|a, b| is_same(*a, *b)).collect();
    let counts = joined(same.iter().map(|s| s.len().to_string()));
    let knots = joined(same.iter().map(|s| exact(s[0])));
    [format!("({counts})"), format!("({knots})")]
}

/// Adds the bodies as one product. With `is_apart` a hollow is a body of its own. `None` when the text gets longer than
/// `limit` bytes.
pub(crate) fn write(
    out: &mut Entities,
    name: &str,
    bodies: &[Body],
    faces: &[Face],
    is_apart: bool,
    limit: usize,
) -> Option<Written> {
    let mut w = Writer {
        out,
        styles: HashMap::new(),
        known: HashMap::new(),
    };
    let title = quoted(name);
    let app = w.out.application();
    let context = w.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let product = w.add(&format!("PRODUCT({title},{title},'',(#{context}))"));
    w.add(&format!(
        "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"
    ));
    let formation = w.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let context = w.add(&format!(
        "PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"
    ));
    let definition = w.add(&format!(
        "PRODUCT_DEFINITION('design','',#{formation},#{context})"
    ));
    let shape = w.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
    let context = w.out.shape_context();
    let origin = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);

    let mut parts = HashMap::new();
    let mut count = 0;
    let mut belong = |own: &[(u64, usize)]| {
        parts.extend(own.iter().map(|(id, _)| (*id, count)));
        count += 1;
    };
    let mut solids = vec![origin];
    let mut sheets = vec![origin];
    let mut styled = Vec::new();
    for body in bodies {
        if w.out.text.len() > limit {
            return None;
        }
        let (outer, mut own) = w.shell(&body.outer, faces);
        belong(&own);
        let mut hollows = Vec::new();
        for part in &body.voids {
            let (shell, more) = w.shell(part, faces);
            belong(&more);
            if is_apart {
                solids.push(w.add(&format!("MANIFOLD_SOLID_BREP('',#{shell})")));
                continue;
            }
            own.extend(more);
            hollows.push(w.add(&format!("ORIENTED_CLOSED_SHELL('',*,#{shell},.F.)")));
        }
        let name = quoted(&body.name);
        let item = if !body.outer.shell.is_closed {
            w.add(&format!("SHELL_BASED_SURFACE_MODEL({name},(#{outer}))"))
        } else if hollows.is_empty() {
            w.add(&format!("MANIFOLD_SOLID_BREP({name},#{outer})"))
        } else {
            w.add(&format!(
                "BREP_WITH_VOIDS({name},#{outer},({}))",
                refs(&hollows)
            ))
        };
        if body.outer.shell.is_closed {
            solids.push(item);
        } else {
            sheets.push(item);
        }
        let colors: Vec<_> = own.iter().map(|(_, face)| faces[*face].color).collect();
        match colors.first() {
            Some(Some(color)) if colors.iter().all(|c| *c == Some(*color)) => {
                styled.push((item, *color));
            }
            _ => styled.extend(
                (own.iter().zip(&colors)).filter_map(|((id, _), color)| Some((*id, (*color)?))),
            ),
        }
    }
    let kinds = [
        ("ADVANCED_BREP_SHAPE_REPRESENTATION", solids),
        ("MANIFOLD_SURFACE_SHAPE_REPRESENTATION", sheets),
    ];
    // Solids and surfaces are apart; the second representation is tied to the first.
    let mut first = None;
    for (kind, items) in kinds.iter().filter(|(_, items)| items.len() > 1) {
        let own = w.add(&format!("{kind}({title},({}),#{context})", refs(items)));
        match first {
            None => {
                w.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#{shape},#{own})"));
                first = Some(own);
            }
            Some(first) => {
                w.add(&format!(
                    "SHAPE_REPRESENTATION_RELATIONSHIP('','',#{first},#{own})"
                ));
            }
        }
    }
    let mut items = Vec::with_capacity(styled.len());
    for (item, color) in styled {
        let style = w.style(color);
        items.push(w.add(&format!("STYLED_ITEM('',(#{style}),#{item})")));
    }
    if !items.is_empty() {
        w.add(&format!(
            "MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',({}),#{context})",
            refs(&items)
        ));
    }
    (w.out.text.len() <= limit).then_some(Written {
        definition,
        shape: first,
        parts,
    })
}
