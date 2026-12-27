//! Taking marks off a triangle model, and giving it finishes.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::marks::Found;
use super::skin::Skin;
use super::{Finish, NO_COLOR, color_of, key_of};
use crate::loaders::{LoadedModel, UNCOLORED};
use crate::math::{cross, dot, sub};

/// The corners of a triangle in no order, by which its back is the same as its front.
fn corners(positions: &[[f32; 3]], t: [u32; 3]) -> [[u32; 3]; 3] {
    // Adding 0 makes one zero of both.
    let mut out = t.map(|i| positions[i as usize].map(|v| (v + 0.0).to_bits()));
    out.sort_unstable();
    out
}

/// Takes the triangles of marks away and closes the faces that they stood on.
pub(super) fn remove(model: &mut LoadedModel, skin: &Skin, marks: &[(String, Found)]) {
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
