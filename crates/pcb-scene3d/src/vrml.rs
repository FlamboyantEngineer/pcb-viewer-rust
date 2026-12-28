//! A reader for the VRML 2 subset that ECAD model libraries use: `Transform` and `Group`
//! hierarchies of `Shape`s with a `Material` and an `IndexedFaceSet`, plus `DEF`/`USE`.
//!
//! KiCad VRML models are drawn in tenths of an inch ([`UNIT_MM`]); [`read`] scales a file to millimetres.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::Material;
use crate::gzip::unpacked;
use crate::loaders::{LoadedModel, ModelError, usable};
use crate::math::{
    IDENTITY, Mat4, apply, cross, dot, mul, normal_transform, normalize, scale, sub, translate,
};
use crate::mesh::Mesh;

/// Millimetres per VRML unit in KiCad models.
pub const UNIT_MM: f64 = 2.54;

/// Deepest node nesting read, in the file and after `USE` expansion. A deeper model is not
/// read: recursion without a bound overflows the stack, an abort that no caller can catch.
const MAX_DEPTH: usize = 256;
const TOO_DEEP: ModelError = ModelError::TooLarge("nesting");
/// Work allowed per input byte, counted in visited nodes plus face indices. `USE` makes a
/// node cost nothing to repeat, so a file of a few hundred bytes can describe millions of
/// triangles; a model that needs more is not read.
const WORK_PER_BYTE: usize = 100;
/// Work allowed for any model, see [`WORK_PER_BYTE`]. Smoothing by `creaseAngle` and cutting
/// large faces have a second budget of the same size: a shape that would pass it is drawn flat,
/// a face that would is drawn as a fan.
const MAX_WORK: usize = 20_000_000;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    Num(f64),
    Str,
    Open(char),
    Close(char),
}

fn tokenize(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            '#' => {
                for c in chars.by_ref() {
                    if matches!(c, '\n' | '\r') {
                        break;
                    }
                }
            }
            '"' => {
                chars.next();
                let mut escaped = false;
                for c in chars.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        break;
                    }
                }
                out.push(Tok::Str);
            }
            '{' | '[' => {
                chars.next();
                out.push(Tok::Open(c));
            }
            '}' | ']' => {
                chars.next();
                out.push(Tok::Close(c));
            }
            c if c.is_whitespace() || c == ',' => {
                chars.next();
            }
            _ => {
                let mut w = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, ',' | '{' | '}' | '[' | ']' | '"' | '#') {
                        break;
                    }
                    w.push(c);
                    chars.next();
                }
                match w.parse::<f64>() {
                    Ok(v) if !w.starts_with(|c: char| c.is_alphabetic()) => out.push(Tok::Num(v)),
                    _ => out.push(Tok::Word(w)),
                }
            }
        }
    }
    out
}

/// Nodes only refer to earlier entries. Dropping the arena never follows a
/// potentially unbounded chain of `USE` references, even on an error path.
type NodeId = usize;

#[derive(Debug, Default)]
struct Node {
    kind: String,
    /// The name that `DEF` gives it.
    name: String,
    fields: HashMap<String, Value>,
}

#[derive(Debug)]
enum Value {
    Nums(Vec<f64>),
    /// Nodes; a `USE` shares its definition rather than copying it.
    Nodes(Vec<NodeId>),
    /// A single word, such as `TRUE` or `FALSE`.
    Word(String),
    Other,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    nodes: Vec<Node>,
    defs: HashMap<String, NodeId>,
    /// Nesting of [`Parser::node`] calls.
    depth: usize,
    /// Set when the nesting passed [`MAX_DEPTH`]: the model is not read.
    too_deep: bool,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }

    /// A node after an optional `DEF name`, or a `USE name`.
    fn node(&mut self) -> Option<NodeId> {
        if self.too_deep || self.depth >= MAX_DEPTH {
            // Stop at once; the callers then only skip tokens, without recursing.
            self.too_deep = true;
            return None;
        }
        self.depth += 1;
        let n = self.node_body();
        self.depth -= 1;
        n
    }

    fn node_body(&mut self) -> Option<NodeId> {
        let Some(Tok::Word(w)) = self.next() else {
            return None;
        };
        match w.as_str() {
            "USE" => {
                let Some(Tok::Word(name)) = self.next() else {
                    return None;
                };
                self.defs.get(&name).copied()
            }
            "DEF" => {
                let Some(Tok::Word(name)) = self.next() else {
                    return None;
                };
                let n = self.node()?;
                self.nodes[n].name.clone_from(&name);
                self.defs.insert(name, n);
                Some(n)
            }
            _ => {
                if self.peek() != Some(&Tok::Open('{')) {
                    return None;
                }
                self.pos += 1;
                let mut node = Node {
                    kind: w,
                    name: String::new(),
                    fields: HashMap::new(),
                };
                loop {
                    match self.next() {
                        None | Some(Tok::Close('}')) => break,
                        Some(Tok::Word(field)) => {
                            if matches!(field.as_str(), "ROUTE" | "PROTO" | "EXTERNPROTO") {
                                continue;
                            }
                            let v = self.value();
                            node.fields.insert(field, v);
                        }
                        Some(_) => {}
                    }
                }
                let id = self.nodes.len();
                self.nodes.push(node);
                Some(id)
            }
        }
    }

    fn value(&mut self) -> Value {
        match self.peek().cloned() {
            Some(Tok::Num(_)) => {
                let mut v = Vec::new();
                while let Some(Tok::Num(x)) = self.peek() {
                    v.push(*x);
                    self.pos += 1;
                }
                Value::Nums(v)
            }
            Some(Tok::Open('[')) => {
                self.pos += 1;
                let mut nums = Vec::new();
                let mut nodes = Vec::new();
                loop {
                    match self.peek().cloned() {
                        None => break,
                        Some(Tok::Close(']')) => {
                            self.pos += 1;
                            break;
                        }
                        Some(Tok::Num(x)) => {
                            nums.push(x);
                            self.pos += 1;
                        }
                        Some(Tok::Word(_)) => {
                            let save = self.pos;
                            if let Some(n) = self.node() {
                                nodes.push(n);
                            } else if self.pos == save {
                                self.pos += 1;
                            }
                        }
                        Some(_) => self.pos += 1,
                    }
                }
                if nodes.is_empty() {
                    Value::Nums(nums)
                } else {
                    Value::Nodes(nodes)
                }
            }
            Some(Tok::Word(w)) => {
                let followed_by_brace = self.toks.get(self.pos + 1) == Some(&Tok::Open('{'));
                if followed_by_brace || w == "USE" || w == "DEF" {
                    match self.node() {
                        Some(n) => Value::Nodes(vec![n]),
                        None => Value::Other,
                    }
                } else {
                    self.pos += 1;
                    Value::Word(w)
                }
            }
            Some(Tok::Str) => {
                while self.peek() == Some(&Tok::Str) {
                    self.pos += 1;
                }
                Value::Other
            }
            _ => {
                self.pos += 1;
                Value::Other
            }
        }
    }
}

impl Node {
    fn nums(&self, name: &str) -> Option<&[f64]> {
        match self.fields.get(name) {
            Some(Value::Nums(v)) => Some(v),
            _ => None,
        }
    }

    /// A boolean field (`TRUE` / `FALSE`), when present.
    fn flag(&self, name: &str) -> Option<bool> {
        match self.fields.get(name) {
            Some(Value::Word(w)) if w == "TRUE" => Some(true),
            Some(Value::Word(w)) if w == "FALSE" => Some(false),
            _ => None,
        }
    }

    fn nodes(&self, name: &str) -> &[NodeId] {
        match self.fields.get(name) {
            Some(Value::Nodes(v)) => v,
            _ => &[],
        }
    }

    fn child<'a>(&self, nodes: &'a [Node], name: &str) -> Option<&'a Node> {
        self.nodes(name).first().map(|&id| &nodes[id])
    }
}

/// Reads a VRML 2 file, or a compressed one, into meshes in millimetres. `unit_mm` is the length of its unit,
/// which the file does not say: [`UNIT_MM`] in the libraries of KiCad, 1 in files of many mechanical
/// programs.
///
/// # Errors
///
/// Why the file cannot be read: [`ModelError::Unsupported`] for VRML 1 (`#VRML V1.0`).
pub fn read(bytes: &[u8], unit_mm: f64) -> Result<LoadedModel, ModelError> {
    let bytes = unpacked(bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim_start().starts_with("#VRML V1.") {
        return Err(ModelError::Unsupported);
    }
    let mut p = Parser {
        toks: tokenize(text),
        pos: 0,
        nodes: Vec::new(),
        defs: HashMap::new(),
        depth: 0,
        too_deep: false,
    };
    let mut roots = Vec::new();
    while p.pos < p.toks.len() {
        let save = p.pos;
        if let Some(n) = p.node() {
            roots.push(n);
        } else if p.pos == save {
            p.pos += 1;
        }
    }
    if p.too_deep {
        return Err(TOO_DEEP);
    }
    let work = text.len().saturating_mul(WORK_PER_BYTE).min(MAX_WORK);
    let mut w = Walk {
        out: LoadedModel::default(),
        by_color: HashMap::new(),
        owners: Vec::new(),
        work,
        finish: work,
        counting: true,
    };
    let root = scale(unit_mm, unit_mm, unit_mm);
    // Counted first, so that a model beyond the limit is refused before anything is built.
    walk(&p.nodes, &roots, root, &mut w)?;
    w.counting = false;
    w.work = work;
    walk(&p.nodes, &roots, root, &mut w)?;
    // One Shape can supply many colours. Bound how often a long DEF
    // identifier can multiply the size of the original file.
    for (mesh, owner) in w.out.meshes.iter_mut().zip(w.owners) {
        if let Some(id) = owner {
            let name = &p.nodes[id].name;
            if !name.is_empty() && name.len() <= 256 {
                mesh.name.clone_from(name);
            }
        }
    }
    usable(w.out)
}

/// What [`walk`] builds, and the work it may still do.
struct Walk {
    out: LoadedModel,
    /// The mesh of each colour, transparency and roughness, in thousandths.
    by_color: HashMap<[u32; 5], usize>,
    /// A colour may combine different shapes. Only their common source can name the region.
    owners: Vec<Option<NodeId>>,
    work: usize,
    /// Work left for smoothing and for cutting large faces.
    finish: usize,
    /// Only the work is added up, nothing is built.
    counting: bool,
}

impl Walk {
    /// Takes `cost` from the work left; fails when it is used up.
    fn spend(&mut self, cost: usize) -> Result<(), ModelError> {
        let left = self.work.checked_sub(cost);
        self.work = left.ok_or(ModelError::TooLarge("repeated shapes"))?;
        Ok(())
    }

    /// Takes `cost` from the work left for smoothing and cutting, when there is that much.
    fn afford(&mut self, cost: usize) -> bool {
        let left = self.finish.checked_sub(cost);
        self.finish = left.unwrap_or(self.finish);
        left.is_some()
    }
}

/// One iterator per open group keeps auxiliary storage bounded by depth,
/// regardless of the number of children or repeated instances.
fn walk(nodes: &[Node], roots: &[NodeId], root: Mat4, w: &mut Walk) -> Result<(), ModelError> {
    let mut stack = vec![(roots.iter(), root)];
    while let Some((siblings, parent)) = stack.last_mut() {
        let Some(&id) = siblings.next() else {
            stack.pop();
            continue;
        };
        w.spend(1)?;
        let n = &nodes[id];
        if n.kind == "Shape" {
            // Each visit transforms every point of the shape, used or not (S6-7).
            let geometry = n.child(nodes, "geometry");
            let indices = geometry
                .and_then(|g| g.nums("coordIndex"))
                .map_or(0, <[f64]>::len);
            let points = geometry
                .and_then(|g| g.child(nodes, "coord"))
                .and_then(|c| c.nums("point"))
                .map_or(0, |p| p.len() / 3);
            w.spend(indices.saturating_add(points))?;
            if !w.counting {
                shape(nodes, id, parent, w);
            }
        } else {
            let children = n.nodes("children");
            if children.is_empty() {
                continue;
            }
            let matrix = if n.kind == "Transform" && !w.counting {
                transform(n, parent)
            } else {
                *parent
            };
            if stack.len() >= MAX_DEPTH {
                return Err(TOO_DEEP);
            }
            stack.push((children.iter(), matrix));
        }
    }
    Ok(())
}

fn transform(n: &Node, m: &Mat4) -> Mat4 {
    let get3 = |name: &str, d: [f64; 3]| {
        n.nums(name)
            .filter(|v| v.len() >= 3)
            .map_or(d, |v| [v[0], v[1], v[2]])
    };
    let t = get3("translation", [0.0; 3]);
    let s = get3("scale", [1.0; 3]);
    let c = get3("center", [0.0; 3]);
    let r = n
        .nums("rotation")
        .filter(|v| v.len() >= 4)
        .map_or(IDENTITY, |v| axis_angle([v[0], v[1], v[2]], v[3]));
    // The scale acts along axes turned by `scaleOrientation`: SR·S·SR⁻¹.
    let (sr, sr_inv) =
        n.nums("scaleOrientation")
            .filter(|v| v.len() >= 4)
            .map_or((IDENTITY, IDENTITY), |v| {
                let axis = [v[0], v[1], v[2]];
                (axis_angle(axis, v[3]), axis_angle(axis, -v[3]))
            });
    let scaled = mul(&sr, &mul(&scale(s[0], s[1], s[2]), &sr_inv));
    let local = mul(
        &translate(t[0] + c[0], t[1] + c[1], t[2] + c[2]),
        &mul(&r, &mul(&scaled, &translate(-c[0], -c[1], -c[2]))),
    );
    mul(m, &local)
}

fn shape(nodes: &[Node], id: NodeId, m: &Mat4, w: &mut Walk) {
    let n = &nodes[id];
    let Some(geom) = n
        .child(nodes, "geometry")
        .filter(|g| g.kind == "IndexedFaceSet")
    else {
        return;
    };
    let Some(points) = geom.child(nodes, "coord").and_then(|c| c.nums("point")) else {
        return;
    };
    let Some(index) = geom.nums("coordIndex") else {
        return;
    };
    let material = n
        .child(nodes, "appearance")
        .and_then(|a| a.child(nodes, "material"));
    let diffuse = material
        .and_then(|m| m.nums("diffuseColor"))
        .filter(|v| v.len() >= 3)
        .map_or([0.6, 0.6, 0.6], |v| [v[0], v[1], v[2]]);
    let alpha = 1.0
        - material
            .and_then(|m| m.nums("transparency"))
            .and_then(|v| v.first().copied())
            .unwrap_or(0.0);
    let shininess = material
        .and_then(|m| m.nums("shininess"))
        .and_then(|v| v.first().copied())
        .unwrap_or(0.2);
    let roughness = (1.0 - shininess as f32).clamp(0.2, 1.0);
    // A name must be given once only, so that a second material of the finish has a number.
    let finish = material.and_then(|m| {
        let name = m.name.trim_end_matches(|c: char| c.is_ascii_digit());
        crate::refine::finish(name.strip_suffix('_').unwrap_or(&m.name))
    });
    // The mesh of one colour; colours of a `Color` node replace the diffuse colour.
    let mesh_for =
        |out: &mut LoadedModel, by_color: &mut HashMap<[u32; 5], usize>, color: [f64; 3]| {
            let rgba = [color[0], color[1], color[2], alpha].map(|v| v as f32);
            let [r, g, b, a] = rgba;
            let key = [r, g, b, a, roughness].map(|v| (v.clamp(0.0, 1.0) * 1000.0).round() as u32);
            *by_color.entry(key).or_insert_with(|| {
                let name = format!("vrml{}", out.materials.len());
                let material = Material::from_srgb_f32(&name, rgba, 0.0, roughness);
                out.materials
                    .push(material.finished(finish.map_or("", |f| f.id)));
                out.meshes.push(Mesh::new(
                    format!("vrml{}", out.meshes.len()),
                    out.materials.len() - 1,
                ));
                out.meshes.len() - 1
            })
        };
    let colors = Colors::of(nodes, geom);
    let (turn, mirrored) = normal_transform(m);
    let given = Normals::of(nodes, geom, turn);
    let world: Vec<[f64; 3]> = points
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| apply(m, *p))
        .collect();
    // `ccw FALSE` lists vertices clockwise seen from the front. A mirroring transform
    // reverses the winding again.
    let reverse = (geom.flag("ccw") == Some(false)) != mirrored;
    let faces = faces(index, world.len(), reverse);
    // Area-weighted face normals (Newell), for flat faces and for smoothing.
    let normals: Vec<[f64; 3]> = faces
        .iter()
        .map(|f| newell(&f.corners.iter().map(|c| world[c.0]).collect::<Vec<_>>()))
        .collect();
    let units: Vec<[f64; 3]> = normals.iter().map(|n| normalize(*n)).collect();
    let mut crease = geom
        .nums("creaseAngle")
        .and_then(|v| v.first().copied())
        .filter(|a| *a > 0.0);
    // The faces around each point, for smoothing.
    let mut around: HashMap<usize, Vec<usize>> = HashMap::new();
    if crease.is_some() {
        for (fi, f) in faces.iter().enumerate() {
            for c in &f.corners {
                let at = around.entry(c.0).or_default();
                // Once per face, however often it names the point.
                if at.last() != Some(&fi) {
                    at.push(fi);
                }
            }
        }
        // Each corner looks at every face around its point.
        let cost = faces
            .iter()
            .flat_map(|f| &f.corners)
            .fold(0usize, |sum, c| sum.saturating_add(around[&c.0].len()));
        if !w.afford(cost) {
            crease = None;
        }
    }
    for (fi, f) in faces.iter().enumerate() {
        let corners: Vec<[f64; 3]> = f.corners.iter().map(|c| world[c.0]).collect();
        let own = units[fi];
        // A corner's normal: the mean of the faces at its point within `creaseAngle` of this
        // face, weighted by their area (VRML 97, 6.23).
        let smooth = |point: usize, limit: f64| -> Option<[f64; 3]> {
            let mut sum = [0.0; 3];
            for &g in &around[&point] {
                let ng = normals[g];
                if dot(own, units[g]) >= limit - 1e-12 {
                    sum = [sum[0] + ng[0], sum[1] + ng[1], sum[2] + ng[2]];
                }
            }
            (dot(sum, sum) > 0.0).then_some(sum)
        };
        let smoothed: Option<Vec<_>> = crease.map(|angle| {
            let limit = angle.cos();
            f.corners.iter().map(|c| smooth(c.0, limit)).collect()
        });
        // Cutting a tangled face looks at every pair of its corners.
        let cut = corners.len() <= 3 || w.afford(corners.len().saturating_pow(2) / 4);
        for t in triangulate(&corners, own, cut) {
            let [a, b, c] = t.map(|k| f.corners[k]);
            let color = colors.triangle([a, b, c], f.ordinal).unwrap_or(diffuse);
            let mi = mesh_for(&mut w.out, &mut w.by_color, color);
            if mi == w.owners.len() {
                w.owners.push(Some(id));
            } else if w.owners[mi] != Some(id) {
                w.owners[mi] = None;
            }
            let mesh = &mut w.out.meshes[mi];
            let p = [a, b, c].map(|k| world[k.0]);
            if given.any() || smoothed.is_some() {
                let normal = |k: usize| {
                    let given = given.get(f.corners[k], f.ordinal);
                    given.or_else(|| smoothed.as_ref().and_then(|s| s[k]))
                };
                mesh.triangle_with_normals(p, t.map(normal));
            } else {
                mesh.triangle(p[0], p[1], p[2]);
            }
        }
    }
}

/// One face of an `IndexedFaceSet`: its corners as (point index, position in `coordIndex`),
/// in front-facing counter-clockwise order, and its number among the faces.
struct Face {
    corners: Vec<(usize, usize)>,
    ordinal: usize,
}

/// The faces of `coordIndex`, each ended by `-1` (or the end of the list); corners naming no
/// point are left out, and faces with fewer than three different points drawn as nothing.
fn faces(index: &[f64], points: usize, reverse: bool) -> Vec<Face> {
    let mut out = Vec::new();
    let mut corners = Vec::new();
    let mut ordinal = 0;
    for (j, &i) in index.iter().chain(std::iter::once(&-1.0)).enumerate() {
        if i < 0.0 {
            if !corners.is_empty() || j < index.len() {
                if has_three_points(&corners) {
                    if reverse {
                        corners.reverse();
                    }
                    out.push(Face {
                        corners: std::mem::take(&mut corners),
                        ordinal,
                    });
                }
                corners.clear();
                ordinal += 1;
            }
        } else if (i as usize) < points {
            corners.push((i as usize, j));
        }
    }
    out
}

/// Whether the corners name at least three different points.
fn has_three_points(corners: &[(usize, usize)]) -> bool {
    let Some(&(first, _)) = corners.first() else {
        return false;
    };
    let mut others = corners.iter().map(|c| c.0).filter(|&p| p != first);
    let second = others.next();
    second.is_some_and(|second| others.any(|p| p != second))
}

/// The colours of an `IndexedFaceSet`'s `Color` node (VRML 97, 6.23): per vertex (the
/// default) through `colorIndex` or else `coordIndex`, or per face through `colorIndex` or
/// else the face's number.
struct Colors<'a> {
    rgb: &'a [[f64; 3]],
    index: &'a [f64],
    per_vertex: bool,
}

impl<'a> Colors<'a> {
    fn of(nodes: &'a [Node], geom: &'a Node) -> Self {
        let rgb = geom
            .child(nodes, "color")
            .and_then(|c| c.nums("color"))
            .map_or(&[][..], |v| v.as_chunks::<3>().0);
        Self {
            rgb,
            index: geom.nums("colorIndex").unwrap_or_default(),
            per_vertex: geom.flag("colorPerVertex") != Some(false),
        }
    }

    fn get(&self, i: Option<f64>) -> Option<[f64; 3]> {
        let i = i.filter(|i| *i >= 0.0)? as usize;
        self.rgb.get(i).copied()
    }

    /// The colour of a triangle: its face's, or the mean of its corners' (a mesh has one
    /// colour per material, so a per-vertex gradient becomes one colour per triangle).
    fn triangle(&self, corners: [(usize, usize); 3], ordinal: usize) -> Option<[f64; 3]> {
        if self.rgb.is_empty() {
            return None;
        }
        if !self.per_vertex {
            let i = if self.index.is_empty() {
                Some(ordinal as f64)
            } else {
                self.index.get(ordinal).copied()
            };
            return self.get(i);
        }
        let mut sum = [0.0; 3];
        for (point, j) in corners {
            let i = if self.index.is_empty() {
                Some(point as f64)
            } else {
                self.index.get(j).copied()
            };
            let c = self.get(i)?;
            sum = [sum[0] + c[0], sum[1] + c[1], sum[2] + c[2]];
        }
        Some(sum.map(|v| v / 3.0))
    }
}

/// The normals of an `IndexedFaceSet`'s `Normal` node (VRML 97, 6.23), which replace those of
/// `creaseAngle`: per vertex (the default) through `normalIndex` or else `coordIndex`, or per
/// face through `normalIndex` or else the face's number.
struct Normals<'a> {
    vectors: &'a [[f64; 3]],
    index: &'a [f64],
    per_vertex: bool,
    /// Turns a normal of the file into one of the model, column-major.
    turn: [f64; 9],
}

impl<'a> Normals<'a> {
    fn of(nodes: &'a [Node], geom: &'a Node, turn: [f64; 9]) -> Self {
        let vectors = geom
            .child(nodes, "normal")
            .and_then(|c| c.nums("vector"))
            .map_or(&[][..], |v| v.as_chunks::<3>().0);
        Self {
            vectors,
            index: geom.nums("normalIndex").unwrap_or_default(),
            per_vertex: geom.flag("normalPerVertex") != Some(false),
            turn,
        }
    }

    fn any(&self) -> bool {
        !self.vectors.is_empty()
    }

    /// The normal at a face's corner, given as (point index, position in `coordIndex`).
    fn get(&self, (point, j): (usize, usize), ordinal: usize) -> Option<[f64; 3]> {
        let (direct, through) = if self.per_vertex {
            (point, j)
        } else {
            (ordinal, ordinal)
        };
        let i = if self.index.is_empty() {
            direct
        } else {
            self.index.get(through).copied().filter(|i| *i >= 0.0)? as usize
        };
        let n = self.vectors.get(i)?;
        let m = &self.turn;
        let turned = [0, 1, 2].map(|k| m[k] * n[0] + m[3 + k] * n[1] + m[6 + k] * n[2]);
        // A vector too long to measure has no direction either.
        let length2 = dot(turned, turned);
        (length2 > 0.0 && length2.is_finite()).then_some(turned)
    }
}

/// The Newell normal of a polygon: its area times two along its unit normal.
fn newell(face: &[[f64; 3]]) -> [f64; 3] {
    let mut n = [0.0; 3];
    for (k, a) in face.iter().enumerate() {
        let b = face[(k + 1) % face.len()];
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    n
}

/// Triangulates one face with unit normal `n` into corner triples: a triangle directly, a
/// larger face with earcut in its own plane (so a concave face is not fanned across its
/// notch), keeping the face's winding. Without `cut` it is fanned.
pub(crate) fn triangulate(face: &[[f64; 3]], n: [f64; 3], cut: bool) -> Vec<[usize; 3]> {
    if face.len() < 3 {
        return Vec::new();
    }
    if face.len() == 3 {
        return vec![[0, 1, 2]];
    }
    let fan = || (1..face.len() - 1).map(|k| [0, k, k + 1]).collect();
    if !cut {
        return fan();
    }
    let helper = if n[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = normalize(cross(helper, n));
    let v = cross(n, u);
    let flat: Vec<[f64; 2]> = face.iter().map(|p| [dot(*p, u), dot(*p, v)]).collect();
    let mut tris: Vec<u32> = Vec::new();
    earcut::Earcut::new().earcut(flat.iter().copied(), &[], &mut tris);
    if tris.is_empty() {
        return fan();
    }
    tris.as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| i as usize);
            // Earcut may return either winding.
            if dot(cross(sub(face[b], face[a]), sub(face[c], face[a])), n) >= 0.0 {
                [a, b, c]
            } else {
                [a, c, b]
            }
        })
        .collect()
}

/// Writes a model as VRML that [`parse`] reads the same: a shape for each mesh, whose material has the
/// name of the finish when it has one.
pub(crate) fn write(model: &LoadedModel) -> String {
    let mut out = String::from("#VRML V2.0 utf8\n");
    let mut names: HashMap<&str, usize> = HashMap::new();
    for mesh in model.meshes.iter().filter(|m| !m.is_empty()) {
        let Some(material) = model.materials.get(mesh.material) else {
            continue;
        };
        let finish = crate::refine::finish(&material.name);
        let def = finish.map_or_else(String::new, |f| {
            let count = names.entry(f.id).or_default();
            *count += 1;
            match count {
                1 => format!("DEF {} ", f.id),
                n => format!("DEF {}_{n} ", f.id),
            }
        });
        let [r, g, b, a] = material.color;
        let rgb = [r, g, b].map(crate::linear_to_srgb);
        // The metals of KiCad's own models reflect in their colour and are darker without a light.
        let shine = if material.metallic > 0.5 { 0.9 } else { 0.12 };
        let [r, g, b] = rgb.map(short::<4>);
        let [sr, sg, sb] = rgb.map(|v| short::<4>(v * shine));
        let _ = write!(
            out,
            "Shape {{\nappearance Appearance {{ material {def}Material {{\n\
             diffuseColor {r} {g} {b}\nspecularColor {sr} {sg} {sb}\nambientIntensity 0.3\n\
             shininess {}\ntransparency {}\n}} }}\n\
             geometry IndexedFaceSet {{\nsolid FALSE\ncoord Coordinate {{ point [\n",
            short::<4>(1.0 - material.roughness),
            short::<4>(1.0 - a),
        );
        // Each point and each normal once: a mesh has them again for each triangle.
        let points = Shared::of(&mesh.positions, |v| short::<6>(v / UNIT_MM as f32));
        let normals = Shared::of(&mesh.normals, short::<3>);
        out.push_str(&points.list);
        out.push_str("] }\nnormal Normal { vector [\n");
        out.push_str(&normals.list);
        out.push_str("] }\ncoordIndex [\n");
        points.write_index(&mesh.indices, &mut out);
        out.push_str("]\nnormalIndex [\n");
        normals.write_index(&mesh.indices, &mut out);
        out.push_str("]\n} }\n");
    }
    out
}

/// Vectors as text, each one once.
struct Shared {
    list: String,
    /// The place in the list for each vector given.
    place: Vec<usize>,
}

impl Shared {
    fn of(vectors: &[[f32; 3]], text: impl Fn(f32) -> String) -> Self {
        let mut list = String::new();
        let mut known: HashMap<String, usize> = HashMap::new();
        let place = vectors.iter().map(|v| {
            let line = v.map(&text).join(" ");
            let next = known.len();
            *known.entry(line).or_insert_with_key(|line| {
                list.push_str(line);
                list.push('\n');
                next
            })
        });
        let place = place.collect();
        Self { list, place }
    }

    fn write_index(&self, indices: &[u32], out: &mut String) {
        for t in indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| self.place.get(i as usize).copied().unwrap_or(0));
            let _ = writeln!(out, "{a} {b} {c} -1");
        }
    }
}

/// A number with up to `N` decimals and no zeros at its end.
fn short<const N: usize>(v: f32) -> String {
    let text = format!("{v:.N$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

fn axis_angle(axis: [f64; 3], angle: f64) -> Mat4 {
    let l = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if l < 1e-12 {
        return IDENTITY;
    }
    let [x, y, z] = axis.map(|v| v / l);
    let (s, c) = angle.sin_cos();
    let t = 1.0 - c;
    [
        t * x * x + c,
        t * x * y + s * z,
        t * x * z - s * y,
        0.0,
        t * x * y - s * z,
        t * y * y + c,
        t * y * z + s * x,
        0.0,
        t * x * z + s * y,
        t * y * z - s * x,
        t * z * z + c,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<LoadedModel> {
        read(text.as_bytes(), UNIT_MM).ok()
    }

    fn face_set(fields: &str, points: &str, index: &str) -> LoadedModel {
        parse(&format!(
            "#VRML V2.0 utf8
            Transform {{ {fields} children [ Shape {{ geometry IndexedFaceSet {{ {points}
              coordIndex [{index}] }} }} ] }}"
        ))
        .unwrap()
    }

    // PV-MOD-4.1
    #[test]
    fn only_an_unambiguous_shape_names_a_colour_mesh() {
        let shape = "Shape { geometry IndexedFaceSet {
            coord Coordinate { point [0 0 0, 1 0 0, 0 1 0] }
            coordIndex [0 1 2 -1] } }";
        let file = format!("#VRML V2.0 utf8\nDEF Silicon_die {shape}");
        let known = parse(&format!("{file} USE Silicon_die")).unwrap();
        assert_eq!(known.meshes[0].name, "Silicon_die");
        for other in [format!("DEF Lead {shape}"), shape.to_owned()] {
            let mixed = parse(&format!("{file} {other}")).unwrap();
            assert_eq!(mixed.meshes.len(), 1);
            assert_eq!(mixed.meshes[0].name, "vrml0");
            assert_eq!(mixed.meshes[0].positions, known.meshes[0].positions);
            assert_eq!(mixed.meshes[0].indices, known.meshes[0].indices);
        }
    }

    #[test]
    fn clockwise_faces_concave_faces_and_scale_orientation() {
        // S3-11: `ccw FALSE` flips the normal.
        let quad = "coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0] }";
        let m = face_set("", &format!("ccw FALSE {quad}"), "0,1,2,3,-1");
        assert!(m.meshes[0].normals.iter().all(|n| n[2] < -0.99));
        let m = face_set("", quad, "0,1,2,3,-1");
        assert!(m.meshes[0].normals.iter().all(|n| n[2] > 0.99));
        // A concave arrow head (area 1.25 units², 8.064 mm²) is not fanned across its notch.
        let arrow = "convex FALSE coord Coordinate { point [0 0 0, 2 1 0, 0 2 0, 0.75 1 0] }";
        let m = face_set("", arrow, "0,1,2,3,-1");
        let mesh = &m.meshes[0];
        let area: f64 = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0
            })
            .sum();
        assert!((area - 1.25 * UNIT_MM * UNIT_MM).abs() < 1e-3, "{area}");
        // scaleOrientation turns the scale axes: (1, 0, 0) goes to (1.5, 0.5, 0) units.
        let m = face_set(
            "scale 2 1 1 scaleOrientation 0 0 1 0.785398163",
            "coord Coordinate { point [1 0 0, 1 0 0, 1 0 0] }",
            "0,1,2,-1",
        );
        let p = m.meshes[0].positions[0];
        assert!((f64::from(p[0]) - 1.5 * UNIT_MM).abs() < 1e-4, "{p:?}");
        assert!((f64::from(p[1]) - 0.5 * UNIT_MM).abs() < 1e-4, "{p:?}");
    }

    /// S3-11: `Color` nodes give per-face and per-vertex colours in place of `diffuseColor`.
    #[test]
    fn color_nodes_colour_faces_and_vertices() {
        let two = "coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0, 2 0 0, 2 1 0] }";
        let red_blue = "color Color { color [1 0 0, 0 0 1, 0 1 0] }";
        let colours = |m: &LoadedModel| {
            let mut c: Vec<_> = m
                .meshes
                .iter()
                .filter(|mesh| !mesh.is_empty())
                .map(|mesh| (m.materials[mesh.material].color, mesh.triangle_count()))
                .collect();
            c.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            c
        };
        // Per face, by face number: the quad red, the triangle blue.
        let m = face_set(
            "",
            &format!("colorPerVertex FALSE {red_blue} {two}"),
            "0,1,2,3,-1,1,4,5,-1",
        );
        assert_eq!(
            colours(&m),
            [([0.0, 0.0, 1.0, 1.0], 1), ([1.0, 0.0, 0.0, 1.0], 2)]
        );
        // Per face through colorIndex: both green.
        let m = face_set(
            "",
            &format!("colorPerVertex FALSE colorIndex [2 2] {red_blue} {two}"),
            "0,1,2,3,-1,1,4,5,-1",
        );
        assert_eq!(colours(&m), [([0.0, 1.0, 0.0, 1.0], 3)]);
        // Per vertex (the default) by coordIndex: a triangle with two red corners and one
        // blue is drawn in their mean, sRGB (2/3, 0, 1/3), linearised.
        let per_point = "color Color { color [1 0 0, 1 0 0, 0 0 1, 0 0 1] }";
        let m = face_set("", &format!("{per_point} {two}"), "0,1,3,-1");
        let [(color, 1)] = colours(&m)[..] else {
            panic!("{:?}", colours(&m))
        };
        let expect = [2.0 / 3.0, 0.0, 1.0 / 3.0].map(|v| crate::srgb_to_linear(v as f32));
        for k in 0..3 {
            assert!(
                (color[k] - expect[k]).abs() < 2e-3,
                "{color:?} vs {expect:?}"
            );
        }
        // Per vertex through colorIndex, which follows coordIndex: all blue.
        let m = face_set(
            "",
            &format!("colorIndex [1 1 1 -1] {red_blue} {two}"),
            "0,1,3,-1",
        );
        assert_eq!(colours(&m), [([0.0, 0.0, 1.0, 1.0], 1)]);
    }

    /// S3-11: `creaseAngle` smooths the normals across edges flatter than it.
    #[test]
    fn crease_angle_smooths_shallow_edges_only() {
        // Two faces meeting along the Y axis at 30 degrees.
        let (s, c) = 30f64.to_radians().sin_cos();
        let roof = format!(
            "coord Coordinate {{ point [0 0 0, 0 1 0, 1 1 0, 1 0 0, -{c} 1 {s}, -{c} 0 {s}] }}"
        );
        let index = "0,3,2,1,-1,0,1,4,5,-1";
        let normal_at_ridge = |crease: &str| {
            let m = face_set("", &format!("{crease} {roof}"), index);
            let mesh = &m.meshes[0];
            mesh.positions
                .iter()
                .zip(&mesh.normals)
                .filter(|(p, _)| p[0].abs() < 1e-6)
                .map(|(_, n)| *n)
                .collect::<Vec<_>>()
        };
        // Flat: each face keeps its own normal at the shared edge.
        let flat = normal_at_ridge("");
        assert!(flat.iter().any(|n| n[2] > 0.99));
        assert!(flat.iter().any(|n| n[2] < 0.99 && n[2] > 0.8));
        // An angle below 30 degrees keeps the edge sharp.
        assert_eq!(normal_at_ridge("creaseAngle 0.5"), flat);
        // Above it, both faces share the bisector at the ridge (15 degrees from +Z).
        let want = 15f32.to_radians().cos();
        let smooth = normal_at_ridge("creaseAngle 0.6");
        assert!(!smooth.is_empty(), "{smooth:?}");
        assert!(
            smooth.iter().all(|n| (n[2] - want).abs() < 1e-5),
            "{smooth:?}"
        );
        // The outer corners keep their own face's normal.
        let m = face_set("", &format!("creaseAngle 0.6 {roof}"), index);
        let mesh = &m.meshes[0];
        assert!(
            mesh.positions
                .iter()
                .zip(&mesh.normals)
                .filter(|(p, _)| (p[0] - 2.54).abs() < 1e-5)
                .all(|(_, n)| n[2] > 0.9999)
        );
    }

    /// A `Normal` node decides the shading, through any transform.
    #[test]
    fn given_normals_replace_the_crease_angle() {
        let square = "coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0] }";
        let index = "0,1,2,3,-1";
        let lean = "normal Normal { vector [0.6 0 0.8, 0 0 1] }";
        let normals = |transform: &str, node: &str| {
            let m = face_set(transform, &format!("creaseAngle 3 {node} {square}"), index);
            let mesh = &m.meshes[0];
            let at = |x: f32| {
                let k = mesh.positions.iter().position(|p| (p[0] - x).abs() < 1e-5);
                mesh.normals[k.expect("a corner there")]
            };
            [
                at(0.0),
                at(mesh.positions.iter().map(|p| p[0]).fold(0.0, f32::max)),
            ]
        };
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-5);
        // Per corner: the first and the last lean, the others are upright.
        let n = normals("", &format!("{lean} normalIndex [0 1 1 0 -1]"));
        assert!(
            near(n[0], [0.6, 0.0, 0.8]) && near(n[1], [0.0, 0.0, 1.0]),
            "{n:?}"
        );
        // Per face, by its number.
        let n = normals("", &format!("{lean} normalPerVertex FALSE"));
        assert!(n.iter().all(|n| near(*n, [0.6, 0.0, 0.8])), "{n:?}");
        // Stretched along X, a normal leans less.
        let n = normals("scale 2 1 1", &format!("{lean} normalPerVertex FALSE"));
        let l = (0.3f32 * 0.3 + 0.8 * 0.8).sqrt();
        assert!(near(n[0], [0.3 / l, 0.0, 0.8 / l]), "{n:?}");
        // An index out of range falls back on the crease angle.
        let n = normals("", &format!("{lean} normalIndex [9 9 9 9 -1]"));
        assert!(near(n[0], [0.0, 0.0, 1.0]), "{n:?}");
    }

    #[test]
    fn a_normal_that_is_not_finite_is_replaced_by_the_face_normal() {
        let m = face_set(
            "rotation 1 1 1 0.5",
            "normal Normal { vector [1e999 0 1] } normalPerVertex FALSE
             coord Coordinate { point [0 0 0, 1 0 0, 1 1 0] }",
            "0,1,2,-1",
        );
        let turned = apply(&axis_angle([1.0; 3], 0.5), [0.0, 0.0, 1.0]);
        for n in &m.meshes[0].normals {
            let close = n
                .iter()
                .zip(turned)
                .all(|(a, b)| (f64::from(*a) - b).abs() < 1e-5);
            assert!(close, "{n:?} vs {turned:?}");
        }
    }

    #[test]
    fn material_values_that_are_not_finite_are_replaced() {
        for (field, color3, roughness) in [
            ("transparency +nan", 1.0, 0.8),
            ("transparency 1e999", 1.0, 0.8),
            ("shininess -nan", 1.0, 0.5),
        ] {
            let m = parse(&format!(
                "#VRML V2.0 utf8
                Shape {{ appearance Appearance {{ material Material {{ {field} }} }}
                  geometry IndexedFaceSet {{ coord Coordinate {{ point [0 0 0, 1 0 0, 0 1 0] }}
                    coordIndex [0,1,2,-1] }} }}"
            ))
            .unwrap();
            let got = &m.materials[0];
            assert!((got.color[3] - color3).abs() < 1e-6, "{field}: {got:?}");
            assert!((got.roughness - roughness).abs() < 1e-6, "{field}: {got:?}");
        }
    }

    #[test]
    fn vrml_1_is_reported_unreadable() {
        assert!(parse("#VRML V1.0 ascii\nSeparator { Coordinate3 { point [0 0 0] } }").is_none());
    }

    #[test]
    fn reads_shapes_with_def_use() {
        let text = r"#VRML V2.0 utf8
            DEF mat Material { diffuseColor 0.1 0.2 0.3 shininess 0.5 }
            Transform { translation 1 0 0 scale 1 1 1 children [
              Shape { appearance Appearance { material USE mat }
                geometry IndexedFaceSet { solid FALSE
                  coord Coordinate { point [0 0 0, 1 0 0, 1 1 0, 0 1 0] }
                  coordIndex [0,1,2,3,-1] } }
            ] }";
        let m = parse(text).unwrap();
        assert_eq!(m.materials.len(), 1);
        // sRGB 0.3 in the file is linear 0.0732 (S3-4).
        assert!((m.materials[0].color[2] - 0.073_239).abs() < 1e-5);
        assert_eq!(m.meshes[0].triangle_count(), 2);
        let (lo, hi) = m.meshes[0].bounds().unwrap();
        assert!((lo[0] - 2.54).abs() < 1e-5 && (hi[0] - 5.08).abs() < 1e-5);
    }
}
