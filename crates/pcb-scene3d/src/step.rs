//! STEP (ISO 10303-21, AP203/AP214/AP242) models: B-rep solids tessellated into meshes.
//!
//! Geometry is read and tessellated with the `truck` crates. This module adds what ECAD models
//! need on top: length units, face and solid colours from `STYLED_ITEM`s, and assembly
//! placements from `REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION`, so multi-part
//! manufacturer models land where they belong.

use std::collections::{HashMap, HashSet};

use truck_meshalgo::prelude::*;
use truck_stepio::r#in::Table;
use truck_stepio::r#in::ruststep::ast::{EntityInstance, Name, Parameter, Record};
use truck_stepio::r#in::ruststep::tables::PlaceHolder;

use crate::Material;
use crate::loaders::LoadedModel;
use crate::math::{IDENTITY, Mat4, apply, mul, rigid_inverse};
use crate::mesh::Mesh;

/// Default chord tolerance for tessellation, millimetres.
pub const TOLERANCE_MM: f64 = 0.01;

const DEFAULT_COLOR: [f32; 4] = [0.55, 0.55, 0.57, 1.0];

/// Reads a STEP file into meshes in millimetres, one mesh per colour.
pub fn parse(text: &str) -> Option<LoadedModel> {
    parse_with_tolerance(text, TOLERANCE_MM)
}

/// [`parse`] with a chosen chord tolerance in millimetres.
pub fn parse_with_tolerance(text: &str, tolerance_mm: f64) -> Option<LoadedModel> {
    let exchange = truck_stepio::r#in::ruststep::parser::parse(text).ok()?;
    let data = exchange.data.first()?;
    let index = Index::new(&data.entities);
    let scale = index.length_scale();
    let table = Table::from_data_section(data);
    let colors = index.colors();
    let placements = index.shell_placements();

    let mut out = LoadedModel::default();
    let mut by_color: HashMap<[u32; 4], usize> = HashMap::new();
    let mut shell_ids: Vec<&u64> = table.shell.keys().collect();
    shell_ids.sort_unstable();
    for &id in shell_ids {
        let shell = &table.shell[&id];
        let Ok(compressed) = table.to_compressed_shell(shell) else {
            continue;
        };
        // Tolerance is in file units.
        let meshed = compressed.robust_triangulation(tolerance_mm / scale);
        let face_ids: Vec<Option<u64>> = shell
            .cfs_faces
            .iter()
            .map(|f| match f {
                PlaceHolder::Ref(Name::Entity(i)) => Some(*i),
                _ => None,
            })
            .collect();
        let ids_match = face_ids.len() == meshed.faces.len();
        let shell_color = index
            .solid_of_shell
            .get(&id)
            .and_then(|s| colors.get(s))
            .or_else(|| colors.get(&id))
            .copied();
        let transforms = placements
            .get(&id)
            .cloned()
            .unwrap_or_else(|| vec![IDENTITY]);
        for (fi, face) in meshed.faces.iter().enumerate() {
            let Some(poly) = &face.surface else { continue };
            let face_color = if ids_match {
                face_ids[fi].and_then(|f| colors.get(&f)).copied()
            } else {
                None
            };
            let color = face_color.or(shell_color).unwrap_or(DEFAULT_COLOR);
            let key = color.map(|v| (v * 1000.0) as u32);
            let mi = *by_color.entry(key).or_insert_with(|| {
                out.materials.push(Material {
                    name: format!("step{}", out.materials.len()),
                    color,
                    metallic: 0.0,
                    roughness: 0.5,
                });
                out.meshes.push(Mesh::new(
                    format!("step{}", out.meshes.len()),
                    out.materials.len() - 1,
                ));
                out.meshes.len() - 1
            });
            for t in &transforms {
                let m = mul(&crate::math::scale(scale, scale, scale), t);
                add_polygon(&mut out.meshes[mi], poly, face.orientation, &m);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn add_polygon(mesh: &mut Mesh, poly: &PolygonMesh, orientation: bool, m: &Mat4) {
    let pos = poly.positions();
    let nor = poly.normals();
    let mut linear = *m;
    linear[12] = 0.0;
    linear[13] = 0.0;
    linear[14] = 0.0;
    let sign = if orientation { 1.0 } else { -1.0 };
    for tri in poly.faces().triangle_iter() {
        let mut p = tri.map(|v| {
            let q = pos[v.pos];
            apply(m, [q.x, q.y, q.z])
        });
        let mut n = tri.map(|v| {
            let q = nor.get(v.nor?)?;
            Some(apply(&linear, [q.x * sign, q.y * sign, q.z * sign]))
        });
        if !orientation {
            p.swap(1, 2);
            n.swap(1, 2);
        }
        mesh.triangle_with_normals(p, n);
    }
}

/// The entities this module reads itself, by id.
struct Index<'a> {
    records: HashMap<u64, Vec<&'a Record>>,
    solid_of_shell: HashMap<u64, u64>,
}

fn args(r: &Record) -> &[Parameter] {
    match &r.parameter {
        Parameter::List(v) => v,
        p => std::slice::from_ref(p),
    }
}

fn as_ref(p: &Parameter) -> Option<u64> {
    match p {
        Parameter::Ref(Name::Entity(i)) => Some(*i),
        _ => None,
    }
}

fn as_f64(p: &Parameter) -> Option<f64> {
    match p {
        Parameter::Real(v) => Some(*v),
        Parameter::Integer(v) => Some(*v as f64),
        Parameter::Typed { parameter, .. } => as_f64(parameter),
        _ => None,
    }
}

fn refs(p: &Parameter, out: &mut Vec<u64>) {
    match p {
        Parameter::Ref(Name::Entity(i)) => out.push(*i),
        Parameter::List(v) => v.iter().for_each(|q| refs(q, out)),
        Parameter::Typed { parameter, .. } => refs(parameter, out),
        _ => {}
    }
}

impl<'a> Index<'a> {
    fn new(entities: &'a [EntityInstance]) -> Self {
        let mut records: HashMap<u64, Vec<&Record>> = HashMap::new();
        for e in entities {
            match e {
                EntityInstance::Simple { id, record } => {
                    records.insert(*id, vec![record]);
                }
                EntityInstance::Complex { id, subsuper } => {
                    records.insert(*id, subsuper.0.iter().collect());
                }
            }
        }
        let mut solid_of_shell = HashMap::new();
        for (id, rs) in &records {
            for r in rs {
                if matches!(r.name.as_str(), "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS")
                    && let Some(shell) = args(r).get(1).and_then(as_ref)
                {
                    solid_of_shell.insert(shell, *id);
                }
            }
        }
        Self {
            records,
            solid_of_shell,
        }
    }

    fn record(&self, id: u64, name: &str) -> Option<&'a Record> {
        self.records
            .get(&id)?
            .iter()
            .find(|r| r.name == name)
            .copied()
    }

    /// Millimetres per file length unit.
    fn length_scale(&self) -> f64 {
        for rs in self.records.values() {
            if !rs.iter().any(|r| r.name == "LENGTH_UNIT") {
                continue;
            }
            for r in rs {
                match r.name.as_str() {
                    "SI_UNIT" => {
                        let prefix = match args(r).first() {
                            Some(Parameter::Enumeration(p)) => p.as_str(),
                            _ => "",
                        };
                        return match prefix {
                            "MILLI" => 1.0,
                            "CENTI" => 10.0,
                            "DECI" => 100.0,
                            "MICRO" => 0.001,
                            "KILO" => 1e6,
                            _ => 1000.0,
                        };
                    }
                    "CONVERSION_BASED_UNIT" => {
                        let name = match args(r).first() {
                            Some(Parameter::String(s)) => s.to_ascii_uppercase(),
                            _ => String::new(),
                        };
                        return match name.as_str() {
                            "INCH" => 25.4,
                            "FOOT" => 304.8,
                            "MIL" | "THOU" => 0.0254,
                            _ => 1.0,
                        };
                    }
                    _ => {}
                }
            }
        }
        1.0
    }

    /// Colour of each styled item (a face, shell or solid). Over-riding styles win.
    fn colors(&self) -> HashMap<u64, [f32; 4]> {
        let mut base = HashMap::new();
        let mut over = HashMap::new();
        for rs in self.records.values() {
            for r in rs {
                let target = match r.name.as_str() {
                    "STYLED_ITEM" => &mut base,
                    "OVER_RIDING_STYLED_ITEM" => &mut over,
                    _ => continue,
                };
                let a = args(r);
                let (Some(styles), Some(item)) = (a.get(1), a.get(2).and_then(as_ref)) else {
                    continue;
                };
                let mut start = Vec::new();
                refs(styles, &mut start);
                if let Some(c) = self.find_color(&start) {
                    target.insert(item, c);
                }
            }
        }
        base.extend(over);
        base
    }

    fn find_color(&self, start: &[u64]) -> Option<[f32; 4]> {
        let mut stack: Vec<u64> = start.to_vec();
        let mut seen = HashSet::new();
        let mut color = None;
        let mut transparency = 0.0f32;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) || seen.len() > 64 {
                continue;
            }
            let Some(rs) = self.records.get(&id) else {
                continue;
            };
            for r in rs {
                let a = args(r);
                match r.name.as_str() {
                    "COLOUR_RGB" if color.is_none() => {
                        let v: Vec<f64> = a.iter().skip(1).filter_map(as_f64).collect();
                        if v.len() >= 3 {
                            color = Some([v[0] as f32, v[1] as f32, v[2] as f32]);
                        }
                    }
                    "DRAUGHTING_PRE_DEFINED_COLOUR" if color.is_none() => {
                        if let Some(Parameter::String(n)) = a.first() {
                            color = predefined(n);
                        }
                    }
                    "SURFACE_STYLE_TRANSPARENT" => {
                        transparency = a.first().and_then(as_f64).unwrap_or(0.0) as f32;
                    }
                    // Curve styles colour edges, not faces.
                    "CURVE_STYLE" => {}
                    _ => {
                        for p in a {
                            refs(p, &mut stack);
                        }
                    }
                }
            }
        }
        color.map(|[r, g, b]| [r, g, b, 1.0 - transparency.clamp(0.0, 1.0)])
    }

    fn axis(&self, id: u64) -> Mat4 {
        let Some(r) = self.record(id, "AXIS2_PLACEMENT_3D") else {
            return IDENTITY;
        };
        let a = args(r);
        let point = |i: Option<&Parameter>| -> Option<[f64; 3]> {
            let id = i.and_then(as_ref)?;
            let rec = self
                .record(id, "CARTESIAN_POINT")
                .or_else(|| self.record(id, "DIRECTION"))?;
            let v: Vec<f64> = match args(rec).get(1)? {
                Parameter::List(l) => l.iter().filter_map(as_f64).collect(),
                _ => return None,
            };
            (v.len() >= 3).then(|| [v[0], v[1], v[2]])
        };
        let o = point(a.get(1)).unwrap_or([0.0; 3]);
        let z = normalize(point(a.get(2)).unwrap_or([0.0, 0.0, 1.0]));
        let x0 = point(a.get(3)).unwrap_or(if z[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        });
        let d = dot(x0, z);
        let x = normalize([x0[0] - d * z[0], x0[1] - d * z[1], x0[2] - d * z[2]]);
        let y = cross(z, x);
        [
            x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, o[0], o[1], o[2],
            1.0,
        ]
    }

    /// For each shell, its placements in the root representation's frame.
    fn shell_placements(&self) -> HashMap<u64, Vec<Mat4>> {
        // Which representation holds each solid or shell.
        let mut rep_of: HashMap<u64, u64> = HashMap::new();
        // child representation -> (parent representation, child-to-parent transform)
        let mut up: HashMap<u64, Vec<(u64, Mat4)>> = HashMap::new();
        for (id, rs) in &self.records {
            for r in rs {
                let name = r.name.as_str();
                if (name.ends_with("SHAPE_REPRESENTATION") || name == "REPRESENTATION")
                    && let Some(items) = args(r).get(1)
                {
                    let mut v = Vec::new();
                    refs(items, &mut v);
                    for i in v {
                        rep_of.entry(i).or_insert(*id);
                    }
                }
            }
            let rel = rs.iter().find(|r| {
                matches!(
                    r.name.as_str(),
                    "REPRESENTATION_RELATIONSHIP" | "SHAPE_REPRESENTATION_RELATIONSHIP"
                )
            });
            let Some(rel) = rel else { continue };
            let a = args(rel);
            let (Some(r1), Some(r2)) = (a.get(2).and_then(as_ref), a.get(3).and_then(as_ref))
            else {
                continue;
            };
            let with_t = rs
                .iter()
                .find(|r| r.name == "REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION");
            if let Some(t) = with_t.and_then(|r| args(r).first().and_then(as_ref)) {
                let m = self
                    .record(t, "ITEM_DEFINED_TRANSFORMATION")
                    .map_or(IDENTITY, |idt| {
                        let a = args(idt);
                        let a1 = a.get(2).and_then(as_ref).map_or(IDENTITY, |i| self.axis(i));
                        let a2 = a.get(3).and_then(as_ref).map_or(IDENTITY, |i| self.axis(i));
                        mul(&a2, &rigid_inverse(&a1))
                    });
                up.entry(r1).or_default().push((r2, m));
            } else {
                // A plain shape-representation link (product shape <-> B-rep): same frame.
                up.entry(r1).or_default().push((r2, IDENTITY));
                up.entry(r2).or_default().push((r1, IDENTITY));
            }
        }
        let mut out = HashMap::new();
        for (&shell, &solid) in &self.solid_of_shell {
            let Some(&rep) = rep_of.get(&solid).or_else(|| rep_of.get(&shell)) else {
                continue;
            };
            let mut found = Vec::new();
            walk_up(rep, IDENTITY, &up, &mut vec![rep], &mut found);
            if found.is_empty() {
                found.push(IDENTITY);
            }
            out.insert(shell, found);
        }
        out
    }
}

/// Collects the transform of every path from `rep` to a representation it cannot leave
/// without revisiting one: the roots of the assembly tree. Identical results are merged.
fn walk_up(
    rep: u64,
    acc: Mat4,
    up: &HashMap<u64, Vec<(u64, Mat4)>>,
    path: &mut Vec<u64>,
    found: &mut Vec<Mat4>,
) {
    if found.len() > 256 || path.len() > 32 {
        return;
    }
    let next: Vec<&(u64, Mat4)> = up
        .get(&rep)
        .map(|v| v.iter().filter(|(p, _)| !path.contains(p)).collect())
        .unwrap_or_default();
    if next.is_empty() {
        if !found
            .iter()
            .any(|f| f.iter().zip(acc.iter()).all(|(a, b)| (a - b).abs() < 1e-9))
        {
            found.push(acc);
        }
        return;
    }
    for (p, m) in next {
        path.push(*p);
        walk_up(*p, mul(m, &acc), up, path, found);
        path.pop();
    }
}

fn predefined(name: &str) -> Option<[f32; 3]> {
    Some(match name.to_ascii_lowercase().as_str() {
        "red" => [1.0, 0.0, 0.0],
        "green" => [0.0, 1.0, 0.0],
        "blue" => [0.0, 0.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0],
        "magenta" => [1.0, 0.0, 1.0],
        "cyan" => [0.0, 1.0, 1.0],
        "black" => [0.0, 0.0, 0.0],
        "white" => [1.0, 1.0, 1.0],
        _ => return None,
    })
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = dot(v, v).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        v.map(|c| c / l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASSEMBLY: &str = "ISO-10303-21;
HEADER;
FILE_DESCRIPTION((''),'2;1');
FILE_NAME('a','',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));
ENDSEC;
DATA;
#1 = CARTESIAN_POINT('',(0.,0.,0.));
#2 = DIRECTION('',(0.,0.,1.));
#3 = DIRECTION('',(1.,0.,0.));
#4 = AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5 = CARTESIAN_POINT('',(10.,0.,0.));
#6 = AXIS2_PLACEMENT_3D('',#5,#2,#3);
#7 = CARTESIAN_POINT('',(0.,5.,0.));
#8 = DIRECTION('',(0.,1.,0.));
#9 = AXIS2_PLACEMENT_3D('',#7,#2,#8);
#10 = CLOSED_SHELL('',(#98));
#11 = MANIFOLD_SOLID_BREP('',#10);
#12 = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#11,#4),#99);
#13 = SHAPE_REPRESENTATION('',(#4),#99);
#14 = SHAPE_REPRESENTATION_RELATIONSHIP('','',#13,#12);
#15 = SHAPE_REPRESENTATION('',(#4,#6,#9),#99);
#16 = ITEM_DEFINED_TRANSFORMATION('','',#4,#6);
#17 = ( REPRESENTATION_RELATIONSHIP('','',#13,#15) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#16) SHAPE_REPRESENTATION_RELATIONSHIP() );
#18 = ITEM_DEFINED_TRANSFORMATION('','',#4,#9);
#19 = ( REPRESENTATION_RELATIONSHIP('','',#13,#15) REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#18) SHAPE_REPRESENTATION_RELATIONSHIP() );
#20 = COLOUR_RGB('',0.2,0.4,0.6);
#21 = FILL_AREA_STYLE_COLOUR('',#20);
#22 = FILL_AREA_STYLE('',(#21));
#23 = SURFACE_STYLE_FILL_AREA(#22);
#24 = SURFACE_SIDE_STYLE('',(#23));
#25 = SURFACE_STYLE_USAGE(.BOTH.,#24);
#26 = PRESENTATION_STYLE_ASSIGNMENT((#25));
#27 = STYLED_ITEM('color',(#26),#11);
#30 = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );
ENDSEC;
END-ISO-10303-21;
";

    fn index_of(text: &str) -> Vec<EntityInstance> {
        let ex = truck_stepio::r#in::ruststep::parser::parse(text).unwrap();
        ex.data[0].entities.clone()
    }

    #[test]
    fn places_assembly_instances() {
        let entities = index_of(ASSEMBLY);
        let index = Index::new(&entities);
        assert!((index.length_scale() - 1.0).abs() < 1e-12);
        let placements = index.shell_placements();
        let mut at: Vec<[f64; 3]> = placements[&10]
            .iter()
            .map(|m| apply(m, [1.0, 0.0, 0.0]))
            .collect();
        at.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(at.len(), 2, "{at:?}");
        // Second instance is turned a quarter turn (X axis along +Y) and moved to (0, 5).
        assert!((at[0][0]).abs() < 1e-9 && (at[0][1] - 6.0).abs() < 1e-9);
        assert!((at[1][0] - 11.0).abs() < 1e-9 && at[1][1].abs() < 1e-9);
    }

    #[test]
    fn reads_solid_colour() {
        let entities = index_of(ASSEMBLY);
        let index = Index::new(&entities);
        let c = index.colors()[&11];
        assert!(
            (c[0] - 0.2).abs() < 1e-6 && (c[2] - 0.6).abs() < 1e-6 && (c[3] - 1.0).abs() < 1e-6
        );
        assert_eq!(index.solid_of_shell[&10], 11);
    }
}
