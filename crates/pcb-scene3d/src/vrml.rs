//! A reader for the VRML 2 subset that ECAD model libraries use: `Transform` and `Group`
//! hierarchies of `Shape`s with a `Material` and an `IndexedFaceSet`, plus `DEF`/`USE`.
//!
//! KiCad VRML models are drawn in tenths of an inch; [`parse`] scales them to millimetres.

use std::collections::HashMap;

use crate::Material;
use crate::loaders::LoadedModel;
use crate::math::{IDENTITY, Mat4, apply, cross, dot, mul, normalize, scale, sub, translate};
use crate::mesh::Mesh;

/// Millimetres per VRML unit in KiCad models.
pub const UNIT_MM: f64 = 2.54;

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
                    if c == '\n' {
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

#[derive(Debug, Clone, Default)]
struct Node {
    kind: String,
    fields: HashMap<String, Value>,
}

#[derive(Debug, Clone)]
enum Value {
    Nums(Vec<f64>),
    Nodes(Vec<Node>),
    /// A single word, such as `TRUE` or `FALSE`.
    Word(String),
    Other,
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    defs: HashMap<String, Node>,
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
    fn node(&mut self) -> Option<Node> {
        let Some(Tok::Word(w)) = self.next() else {
            return None;
        };
        match w.as_str() {
            "USE" => {
                let Some(Tok::Word(name)) = self.next() else {
                    return None;
                };
                self.defs.get(&name).cloned()
            }
            "DEF" => {
                let Some(Tok::Word(name)) = self.next() else {
                    return None;
                };
                let n = self.node()?;
                self.defs.insert(name, n.clone());
                Some(n)
            }
            _ => {
                if self.peek() != Some(&Tok::Open('{')) {
                    return None;
                }
                self.pos += 1;
                let mut node = Node {
                    kind: w,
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
                Some(node)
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

    fn nodes(&self, name: &str) -> &[Node] {
        match self.fields.get(name) {
            Some(Value::Nodes(v)) => v,
            _ => &[],
        }
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.nodes(name).first()
    }
}

/// Parses a VRML 2 file into meshes in millimetres (scaled by [`UNIT_MM`]). VRML 1 files
/// (`#VRML V1.0`) are not read: `None`, so the caller reports the model as missing.
pub fn parse(text: &str) -> Option<LoadedModel> {
    if text.trim_start().starts_with("#VRML V1.") {
        return None;
    }
    let mut p = Parser {
        toks: tokenize(text),
        pos: 0,
        defs: HashMap::new(),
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
    let mut out = LoadedModel::default();
    let mut by_color: HashMap<[u32; 4], usize> = HashMap::new();
    let root = scale(UNIT_MM, UNIT_MM, UNIT_MM);
    for n in &roots {
        walk(n, &root, &mut out, &mut by_color);
    }
    Some(out)
}

fn walk(n: &Node, m: &Mat4, out: &mut LoadedModel, by_color: &mut HashMap<[u32; 4], usize>) {
    match n.kind.as_str() {
        "Transform" => {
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
            let (sr, sr_inv) = n.nums("scaleOrientation").filter(|v| v.len() >= 4).map_or(
                (IDENTITY, IDENTITY),
                |v| {
                    let axis = [v[0], v[1], v[2]];
                    (axis_angle(axis, v[3]), axis_angle(axis, -v[3]))
                },
            );
            let scaled = mul(&sr, &mul(&scale(s[0], s[1], s[2]), &sr_inv));
            let local = mul(
                &translate(t[0] + c[0], t[1] + c[1], t[2] + c[2]),
                &mul(&r, &mul(&scaled, &translate(-c[0], -c[1], -c[2]))),
            );
            let m = mul(m, &local);
            for child in n.nodes("children") {
                walk(child, &m, out, by_color);
            }
        }
        "Shape" => shape(n, m, out, by_color),
        _ => {
            for child in n.nodes("children") {
                walk(child, m, out, by_color);
            }
        }
    }
}

fn shape(n: &Node, m: &Mat4, out: &mut LoadedModel, by_color: &mut HashMap<[u32; 4], usize>) {
    let Some(geom) = n.child("geometry").filter(|g| g.kind == "IndexedFaceSet") else {
        return;
    };
    let Some(points) = geom.child("coord").and_then(|c| c.nums("point")) else {
        return;
    };
    let Some(index) = geom.nums("coordIndex") else {
        return;
    };
    let material = n.child("appearance").and_then(|a| a.child("material"));
    let color = material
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
    let rgba = [color[0], color[1], color[2], alpha].map(|v| v as f32);
    let key = rgba.map(|v| (v * 1000.0) as u32);
    let mi = *by_color.entry(key).or_insert_with(|| {
        out.materials.push(Material::from_srgb_f32(
            &format!("vrml{}", out.materials.len()),
            rgba,
            0.0,
            (1.0 - shininess as f32).clamp(0.2, 1.0),
        ));
        out.meshes.push(Mesh::new(
            format!("vrml{}", out.meshes.len()),
            out.materials.len() - 1,
        ));
        out.meshes.len() - 1
    });
    let mesh = &mut out.meshes[mi];
    let pt = |i: f64| -> Option<[f64; 3]> {
        let i = i as usize;
        let p = points.get(i * 3..i * 3 + 3)?;
        Some(apply(m, [p[0], p[1], p[2]]))
    };
    // `ccw FALSE` lists vertices clockwise seen from the front. A mirroring transform
    // reverses the winding again.
    let mirrored = det3(m) < 0.0;
    let reverse = (geom.flag("ccw") == Some(false)) != mirrored;
    let mut face: Vec<[f64; 3]> = Vec::new();
    for &i in index.iter().chain(std::iter::once(&-1.0)) {
        if i < 0.0 {
            if reverse {
                face.reverse();
            }
            polygon(mesh, &face);
            face.clear();
        } else if let Some(p) = pt(i) {
            face.push(p);
        }
    }
}

fn det3(m: &Mat4) -> f64 {
    m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
        + m[8] * (m[1] * m[6] - m[5] * m[2])
}

/// Triangulates one face: a triangle directly, a larger face with earcut in its own plane
/// (so a concave face is not fanned across its notch).
fn polygon(mesh: &mut Mesh, face: &[[f64; 3]]) {
    match face.len() {
        0..=2 => {}
        3 => mesh.triangle(face[0], face[1], face[2]),
        _ => {
            // Newell normal, then a 2D frame in the face plane.
            let mut n = [0.0; 3];
            for (k, a) in face.iter().enumerate() {
                let b = face[(k + 1) % face.len()];
                n[0] += (a[1] - b[1]) * (a[2] + b[2]);
                n[1] += (a[2] - b[2]) * (a[0] + b[0]);
                n[2] += (a[0] - b[0]) * (a[1] + b[1]);
            }
            let n = normalize(n);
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
                for k in 1..face.len() - 1 {
                    mesh.triangle(face[0], face[k], face[k + 1]);
                }
                return;
            }
            for t in tris.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| face[i as usize]);
                // Keep the face's own winding (earcut may return either).
                let ccw = dot(cross(sub(b, a), sub(c, a)), n) >= 0.0;
                if ccw {
                    mesh.triangle(a, b, c);
                } else {
                    mesh.triangle(a, c, b);
                }
            }
        }
    }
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

    fn face_set(fields: &str, points: &str, index: &str) -> LoadedModel {
        parse(&format!(
            "#VRML V2.0 utf8
            Transform {{ {fields} children [ Shape {{ geometry IndexedFaceSet {{ {points}
              coordIndex [{index}] }} }} ] }}"
        ))
        .unwrap()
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
