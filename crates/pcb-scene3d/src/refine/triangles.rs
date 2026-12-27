//! Taking marks off a triangle model, and giving it finishes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::marks::Found;
use super::skin::Skin;
use super::{Finish, NO_COLOR, color_of, key_of};
use crate::loaders::{LoadedModel, UNCOLORED};
use crate::math::{cross, dot, sub};
use crate::mesh::Mesh;

/// The corners of a triangle in no order, by which its back is the same as its front.
fn corners(positions: &[[f32; 3]], t: [u32; 3]) -> [[u32; 3]; 3] {
    // Adding 0 makes one zero of both.
    let mut out = t.map(|i| positions[i as usize].map(|v| (v + 0.0).to_bits()));
    out.sort_unstable();
    out
}

/// The triangles that get a finish of their own, by their corners.
#[derive(Default)]
pub(super) struct Cover {
    faces: BTreeMap<usize, &'static Finish>,
    triangles: HashMap<[[u32; 3]; 3], &'static Finish>,
}

impl Cover {
    /// For faces of `skin`.
    pub fn new(model: &LoadedModel, skin: &Skin, faces: BTreeMap<usize, &'static Finish>) -> Self {
        let mut triangles = HashMap::new();
        for (face, finish) in &faces {
            for &(m, k) in &skin.faces[*face].cells {
                let mesh = &model.meshes[m];
                if let Some(t) = mesh.indices.as_chunks::<3>().0.get(k) {
                    triangles.insert(corners(&mesh.positions, *t), *finish);
                }
            }
        }
        Self { faces, triangles }
    }

    /// Moves the triangles into meshes of their own, one for each mesh and finish.
    pub fn apply(&self, model: &mut LoadedModel) {
        if self.triangles.is_empty() {
            return;
        }
        let mut added = Vec::new();
        for mesh in &mut model.meshes {
            let mut own: BTreeMap<&str, (&Finish, Vec<u32>)> = BTreeMap::new();
            let mut rest = Vec::with_capacity(mesh.indices.len());
            for t in mesh.indices.as_chunks::<3>().0 {
                match self.triangles.get(&corners(&mesh.positions, *t)) {
                    Some(finish) => own
                        .entry(finish.id)
                        .or_insert((finish, Vec::new()))
                        .1
                        .extend(t),
                    None => rest.extend(t),
                }
            }
            if own.is_empty() {
                continue;
            }
            mesh.indices = rest;
            let alpha = model
                .materials
                .get(mesh.material)
                .map_or(1.0, |m| m.color[3]);
            for (finish, indices) in own.into_values() {
                let material = finish.material(alpha);
                let at = model.materials.iter().position(|m| *m == material);
                let at = at.unwrap_or_else(|| {
                    model.materials.push(material);
                    model.materials.len() - 1
                });
                let mut new = Mesh::new(mesh.name.clone(), at);
                let mut places: HashMap<u32, u32> = HashMap::new();
                for i in indices {
                    let next = new.positions.len() as u32;
                    let place = *places.entry(i).or_insert(next);
                    if place == next {
                        new.positions.push(mesh.positions[i as usize]);
                        new.normals.push(mesh.normals[i as usize]);
                    }
                    new.indices.push(place);
                }
                added.push(new);
            }
        }
        model.meshes.retain(|m| !m.is_empty());
        model.meshes.extend(added);
    }
}

/// Takes the triangles of marks away and closes the faces that they stood on.
pub(super) fn remove(
    model: &mut LoadedModel,
    skin: &Skin,
    marks: &[(String, Found)],
    cover: &mut Cover,
) {
    let faces: BTreeSet<usize> = marks.iter().flat_map(|(_, m)| &m.faces).copied().collect();
    let cells = faces.iter().flat_map(|f| &skin.faces[*f].cells);
    let gone: HashSet<_> = cells
        .filter_map(|&(m, k)| {
            let mesh = &model.meshes[m];
            let t = mesh.indices.as_chunks::<3>().0.get(k)?;
            Some(corners(&mesh.positions, *t))
        })
        .collect();
    for mesh in &mut model.meshes {
        let positions = &mesh.positions;
        let old = std::mem::take(&mut mesh.indices);
        let kept = old.as_chunks::<3>().0.iter();
        let kept = kept.filter(|t| !gone.contains(&corners(positions, **t)));
        mesh.indices = kept.flatten().copied().collect();
    }
    let hosts = marks.iter().flat_map(|(_, m)| &m.hosts);
    for &(face, ring) in hosts.filter(|(face, _)| !faces.contains(face)) {
        let finish = cover.faces.get(&face).copied();
        let face = &skin.faces[face];
        let (Some(&(mesh, _)), Some(normal)) = (face.cells.first(), face.flat) else {
            continue;
        };
        let line = &face.rings[ring].line;
        let points = &line[..line.len().saturating_sub(1)];
        for t in crate::vrml::triangulate(points, normal, true) {
            // An inner outline runs the other way round than the face it is in.
            let [a, b, c] = t.map(|i| points[i]);
            if dot(cross(sub(b, a), sub(c, a)), normal) >= 0.0 {
                model.meshes[mesh].triangle(a, b, c);
            } else {
                model.meshes[mesh].triangle(a, c, b);
            }
            if let Some(finish) = finish {
                let last = model.meshes[mesh].indices.last_chunk::<3>();
                let key = last.map(|t| corners(&model.meshes[mesh].positions, *t));
                cover.triangles.extend(key.map(|k| (k, finish)));
            }
        }
    }
}

/// Gives each colour that is named its finish.
pub(super) fn paint(model: &mut LoadedModel, finishes: &BTreeMap<String, &'static Finish>) {
    for material in &mut model.materials {
        let key = if material.name == UNCOLORED {
            NO_COLOR.to_owned()
        } else {
            key_of(color_of(material))
        };
        if let Some(finish) = finishes.get(&key) {
            *material = finish.material(material.color[3]);
        }
    }
}
