//! The bodies, made here so that every contact has a size that is known.

use std::sync::Arc;

use ecad_egui::contact::geometry_of;
use ecad_egui::scene3d::Scene3dData;
use pcb_scene3d::contact::{BodyId, Geometry, GeometryError};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::math::{Mat4, mul, rotate_x, rotate_z, translate};
use pcb_scene3d::mesh::{Mesh, Xy, circle};
use pcb_scene3d::{Material, Scene};

/// One body of the assembly. Copies of a part share its scene and its geometry.
#[derive(Debug, Clone)]
pub struct Part {
    /// Its number, from 1 on.
    pub id: BodyId,
    /// What it is called.
    pub name: &'static str,
    /// Its triangles in its own frame.
    pub scene: Arc<Scene3dData>,
    /// The same for the checks.
    pub geometry: Arc<Geometry>,
    /// Where it is.
    pub pose: Mat4,
}

/// The connector, which can be moved.
pub const CONNECTOR: BodyId = 14;
/// The lid, which hides the rest.
pub const LID: BodyId = 2;

fn rectangle(half: Xy) -> Vec<Xy> {
    let [x, y] = half;
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

fn solid(rings: &[Vec<Xy>], from: f64, to: f64) -> Mesh {
    let mut mesh = Mesh::new("body", 0);
    mesh.prism(rings, from, to);
    mesh
}

fn block(half: Xy, from: f64, to: f64) -> Mesh {
    solid(&[rectangle(half)], from, to)
}

/// A box without a lid, walls and floor 2 mm thick.
fn tray() -> Mesh {
    let (outer, inner) = (rectangle([32.0, 22.0]), rectangle([30.0, 20.0]));
    let mut mesh = Mesh::new("body", 0);
    mesh.wall(&outer, 0.0, 14.0, true);
    mesh.wall(&inner, 2.0, 14.0, false);
    mesh.flat(std::slice::from_ref(&outer), 0.0, false);
    mesh.flat(std::slice::from_ref(&inner), 2.0, true);
    mesh.flat(&[outer, inner], 14.0, true);
    mesh
}

/// A screw with a shaft 3 mm across, the underside of its head at height 0.
fn screw() -> Mesh {
    let (shaft, head) = (circle([0.0; 2], 1.5, 24), circle([0.0; 2], 2.8, 24));
    let mut mesh = Mesh::new("body", 0);
    mesh.wall(&shaft, -4.6, 0.0, true);
    mesh.flat(std::slice::from_ref(&shaft), -4.6, false);
    mesh.flat(&[head.clone(), shaft], 0.0, false);
    mesh.wall(&head, 0.0, 1.8, true);
    mesh.flat(&[head], 1.8, true);
    mesh
}

/// A closed can with a void in it.
fn can() -> Mesh {
    let (outer, inner) = (circle([0.0; 2], 3.0, 48), circle([0.0; 2], 2.4, 48));
    let mut mesh = solid(std::slice::from_ref(&outer), 0.0, 5.0);
    mesh.wall(&inner, 0.6, 4.4, false);
    mesh.flat(std::slice::from_ref(&inner), 0.6, true);
    mesh.flat(&[inner], 4.4, false);
    mesh
}

/// A pyramid 6.4 mm high.
fn spring() -> Mesh {
    let base = rectangle([1.5, 1.5]);
    let mut mesh = Mesh::new("body", 0);
    mesh.flat(std::slice::from_ref(&base), 0.0, false);
    for (i, p) in base.iter().enumerate() {
        let q = base[(i + 1) % base.len()];
        mesh.triangle([p[0], p[1], 0.0], [q[0], q[1], 0.0], [0.0, 0.0, 6.4]);
    }
    mesh
}

/// A cover of sheet without thickness, open below.
fn cover() -> Mesh {
    let ring = rectangle([4.0, 3.0]);
    let mut mesh = Mesh::new("body", 0);
    mesh.wall(&ring, 0.0, 2.4, true);
    mesh.flat(&[ring], 2.4, true);
    mesh
}

/// A part seen in one colour, with its geometry.
pub(crate) fn prepare(
    mesh: Mesh,
    color: [f32; 3],
) -> Result<(Arc<Scene3dData>, Arc<Geometry>), GeometryError> {
    let [r, g, b] = color;
    let scene = Scene {
        materials: vec![Material::from_srgb_f32("body", [r, g, b, 1.0], 0.0, 0.5)],
        meshes: vec![mesh],
        ..Scene::default()
    };
    let scene = Scene3dData::from_scene(&scene, &ecad_model::Board::default(), &mut NoModels);
    let geometry = geometry_of(&scene, |_| true)?;
    Ok((Arc::new(scene), Arc::new(geometry)))
}

/// The assembly: a board on four standoffs in a tray with a lid.
///
/// # Errors
/// When a body has no triangles.
pub fn parts() -> Result<Vec<Part>, GeometryError> {
    const METAL: [f32; 3] = [0.62, 0.65, 0.69];
    const DARK: [f32; 3] = [0.2, 0.21, 0.24];
    const COPPER: [f32; 3] = [0.77, 0.46, 0.25];
    let corners = [[-22.0, -12.0], [22.0, -12.0], [22.0, 12.0], [-22.0, 12.0]];
    let at = |[x, y]: Xy, z: f64| translate(x, y, z);

    let mut plate = vec![rectangle([27.0, 17.0])];
    plate.extend(corners.map(|c| circle(c, 1.6, 48)));
    let standoff = [circle([0.0; 2], 2.5, 32), circle([0.0; 2], 1.5, 32)];
    let cable = |along: f64| {
        let turned = mul(&rotate_z(45.0), &translate(0.0, along, 0.0));
        mul(&translate(-14.0, 5.0, 10.0), &turned)
    };
    let four = |z: f64| corners.map(|c| at(c, z));
    let lying = mul(&translate(-12.0, -5.0, 9.1), &rotate_x(90.0));

    let kinds: [(&'static str, Mesh, [f32; 3], Vec<Mat4>); 14] = [
        ("Tray", tray(), METAL, vec![translate(0.0, 0.0, 0.0)]),
        (
            "Lid",
            block([32.0, 22.0], 0.0, 2.0),
            METAL,
            vec![translate(0.0, 0.0, 14.0)],
        ),
        (
            "Standoff",
            solid(&standoff, 0.0, 4.0),
            COPPER,
            four(2.0).to_vec(),
        ),
        (
            "Board",
            solid(&plate, 0.0, 1.6),
            [0.1, 0.42, 0.25],
            vec![translate(0.0, 0.0, 6.0)],
        ),
        ("Screw", screw(), METAL, four(7.6).to_vec()),
        (
            "Processor",
            block([6.0, 6.0], 0.0, 1.2),
            DARK,
            vec![translate(0.0, 0.0, 7.6)],
        ),
        (
            "Heat spreader",
            block([5.0, 5.0], 0.0, 5.15),
            COPPER,
            vec![translate(0.0, 0.0, 8.8)],
        ),
        (
            "Connector",
            block([3.2, 4.0], 0.0, 5.0),
            DARK,
            vec![translate(27.2, 0.0, 7.6)],
        ),
        ("Can", can(), METAL, vec![translate(12.0, 8.0, 7.6)]),
        (
            "Element in the can",
            solid(&[circle([0.0; 2], 2.0, 48)], 0.0, 3.0),
            COPPER,
            vec![translate(12.0, 8.0, 8.6)],
        ),
        (
            "Rod",
            solid(&[circle([0.0; 2], 1.5, 32)], 0.0, 8.0),
            DARK,
            vec![lying],
        ),
        ("Spring", spring(), COPPER, vec![translate(12.0, 1.0, 7.6)]),
        ("Cover", cover(), METAL, vec![translate(12.0, -8.0, 7.6)]),
        (
            "Cable",
            block([7.0, 0.5], 0.0, 1.0),
            [0.75, 0.2, 0.2],
            vec![cable(0.0), cable(1.5)],
        ),
    ];
    let mut parts = Vec::new();
    for (name, mesh, color, poses) in kinds {
        let (scene, geometry) = prepare(mesh, color)?;
        for pose in poses {
            parts.push(Part {
                id: parts.len() as BodyId + 1,
                name,
                scene: Arc::clone(&scene),
                geometry: Arc::clone(&geometry),
                pose,
            });
        }
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::contact::{Assembly, Class, ContactShape, Reason, Report, Settings, Validity};

    fn checked() -> (Vec<Part>, Report) {
        let parts = parts().unwrap();
        let mut assembly = Assembly::new(Settings::default()).unwrap();
        for part in &parts {
            let geometry = Arc::clone(&part.geometry);
            assembly.insert(part.id, 1, geometry, part.pose).unwrap();
        }
        let report = assembly.check(&|_| true);
        (parts, report)
    }

    #[test]
    fn the_names_given_to_two_bodies_are_theirs() {
        let parts = parts().unwrap();
        let name = |id| parts.iter().find(|p| p.id == id).unwrap().name;
        assert_eq!((name(LID), name(CONNECTOR)), ("Lid", "Connector"));
        let open = parts
            .iter()
            .filter(|p| p.geometry.validity() != Validity::Closed);
        assert_eq!(open.map(|p| p.name).collect::<Vec<_>>(), ["Cover"]);
    }

    #[test]
    fn every_pair_of_the_assembly_is_what_it_was_made_to_be() {
        let (parts, report) = checked();
        let ids = |name: &str| -> Vec<BodyId> {
            let named = parts.iter().filter(|p| p.name == name);
            named.map(|p| p.id).collect()
        };
        let mut expected = 0;
        let mut pairs = |a: &str, b: &str, class: Class, area: f64, count: usize| {
            let (of_a, of_b) = (ids(a), ids(b));
            let found: Vec<_> = (report.pairs.iter())
                .filter(|p| p.class == class)
                .filter(|p| {
                    let [s, t] = p.bodies;
                    (of_a.contains(&s) && of_b.contains(&t))
                        || (of_a.contains(&t) && of_b.contains(&s))
                })
                .collect();
            assert_eq!(found.len(), count, "{a} and {b}");
            for pair in &found {
                let got = pair.area();
                assert!((got - area).abs() < 0.01, "{a} and {b}: {got} mm²");
            }
            expected += count;
            found
        };
        // The area of a regular polygon with its corners on a circle.
        let round = |r: f64, n: f64| n / 2.0 * r * r * (std::f64::consts::TAU / n).sin();

        pairs("Tray", "Lid", Class::Touching, 416.0, 1);
        let ring = round(2.5, 32.0) - round(1.5, 32.0);
        pairs("Tray", "Standoff", Class::Touching, ring, 4);
        let ring = round(2.5, 32.0) - round(1.6, 48.0);
        pairs("Board", "Standoff", Class::Touching, ring, 4);
        let ring = round(2.8, 24.0) - round(1.6, 48.0);
        pairs("Board", "Screw", Class::Touching, ring, 4);
        pairs("Board", "Processor", Class::Touching, 144.0, 1);
        pairs("Processor", "Heat spreader", Class::Touching, 100.0, 1);
        pairs("Board", "Connector", Class::Touching, 3.0 * 8.0, 1);
        pairs("Board", "Can", Class::Touching, round(3.0, 48.0), 1);
        pairs("Board", "Spring", Class::Touching, 9.0, 1);
        let rod = pairs("Board", "Rod", Class::Touching, 0.0, 1);
        let [line] = rod[0].contacts.as_slice() else {
            panic!("one line, not {:?}", rod[0].contacts);
        };
        let ContactShape::Line { length, .. } = line.shape else {
            panic!("a line, not {line:?}");
        };
        // Either end reaches out by the touching distance.
        assert!((length - 8.0).abs() < 0.003, "{length} mm");
        pairs("Lid", "Spring", Class::Touching, 0.0, 1);

        let gap = pairs("Lid", "Heat spreader", Class::WithinTolerance, 0.0, 1);
        assert!((gap[0].separation - 0.05).abs() < 1e-5);
        let clash = pairs("Tray", "Connector", Class::Overlapping, 0.0, 1);
        let overlap = clash[0].overlap.as_ref().unwrap();
        assert!((overlap.thickness - 0.4).abs() < 0.002);
        assert!((overlap.volume.unwrap().value - 16.0).abs() < 0.2);
        let inside = pairs("Can", "Element in the can", Class::Separated, 0.0, 1);
        assert!((inside[0].separation - 0.4).abs() < 0.01);
        let cables = pairs("Cable", "Cable", Class::Separated, 0.0, 1);
        assert!((cables[0].separation - 0.5).abs() < 1e-5);

        let screws = report
            .pairs
            .iter()
            .filter(|p| p.reason == Some(Reason::Approximation));
        let screws: Vec<_> = screws.collect();
        assert_eq!(screws.len(), 4);
        let names = |p: &pcb_scene3d::contact::PairResult| {
            p.bodies
                .map(|id| parts.iter().find(|q| q.id == id).unwrap().name)
        };
        assert!(screws.iter().all(|p| names(p) == ["Standoff", "Screw"]));
        let open: Vec<_> = (report.pairs.iter())
            .filter(|p| p.reason == Some(Reason::OpenSurface))
            .map(|p| names(p))
            .collect();
        assert_eq!(open, [["Board", "Cover"]]);
        let rest = report.pairs.len() - expected - screws.len() - open.len();
        let apart = report
            .pairs
            .iter()
            .filter(|p| p.class == Class::Separated)
            .count();
        assert_eq!(
            rest,
            apart - 2,
            "only bodies that are apart are not named above"
        );
    }
}
