use super::*;
use crate::geometry::{cross, length, sub};

fn info() -> FieldInfo {
    FieldInfo {
        id: "t".into(),
        name: "Temperature".into(),
        unit: "K".into(),
        ..FieldInfo::default()
    }
}

fn reference() -> (Vec<V3>, Vec<Element>) {
    // Prism and tetrahedron share numerical nodes. The adjacent hex has
    // its own trace nodes even where the world positions agree.
    let nodes = vec![
        [0., 0., 0.],
        [1., 0., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        [1., 0., 1.],
        [0., 1., 1.],
        [0., 0., 2.],
        [-1., 0., 0.],
        [0., 0., 0.],
        [0., 1., 0.],
        [-1., 1., 0.],
        [-1., 0., 1.],
        [0., 0., 1.],
        [0., 1., 1.],
        [-1., 1., 1.],
    ];
    let elements = vec![
        Element {
            region: 10,
            connectivity: Connectivity::Wedge([0, 1, 2, 3, 4, 5]),
        },
        Element {
            region: 20,
            connectivity: Connectivity::Tet([3, 4, 5, 6]),
        },
        Element {
            region: 30,
            connectivity: Connectivity::Hex([7, 8, 9, 10, 11, 12, 13, 14]),
        },
    ];
    (nodes, elements)
}

fn turn([x, y, z]: V3) -> V3 {
    [20. + 0.8 * x - 0.6 * y, 10. + 0.6 * x + 0.8 * y, z - 3.]
}
fn exact([x, y, z]: V3) -> f32 {
    (300. + 2. * x - 3. * y + z) as f32
}

#[test]
fn rotated_linear_patch_tests_every_shape_and_rejects_empty_corners() {
    let (nodes, elements) = reference();
    let mesh = ElementMesh::new(4, nodes.into_iter().map(turn).collect(), elements).unwrap();
    let samples = Samples::new(
        mesh.nodes_mm()
            .iter()
            .copied()
            .map(exact)
            .collect::<Vec<_>>(),
    );
    let field = mesh.field(4, info(), Association::Vertex, samples).unwrap();
    for (id, point) in [
        (0, [0.1, 0.4, 0.2]),
        (1, [0.25, 0.25, 1.25]),
        (2, [-0.3, 0.2, 0.6]),
        (0, [0.2, 0.3, 1.]),
    ] {
        let p = turn(point);
        let hit = field.sample(p);
        assert_eq!(hit.sample, Some(id));
        assert!((hit.reading.value().unwrap() - exact(p)).abs() < 1e-4);
    }
    for point in [[0.8, 0.8, 0.5], [0.5, 0.4, 1.2], [0., 0., -0.001]] {
        assert_eq!(field.sample(turn(point)), VolumeHit::OUTSIDE);
    }
}

#[test]
fn coincident_traces_require_a_side_and_keep_missing_values() {
    let (nodes, elements) = reference();
    let mesh = ElementMesh::new(8, nodes, elements).unwrap();
    let samples = Samples::from_readings((0..15).map(|i| match i {
        6 => Reading::None(Validity::Masked),
        7.. => Reading::Value(315.),
        _ => Reading::Value(285.),
    }));
    let field = mesh.field(8, info(), Association::Vertex, samples).unwrap();
    let p = [0., 0.375, 0.625];
    assert_eq!(field.sample(p), VolumeHit::OUTSIDE);
    assert_eq!(
        field.sample_on(p, Side::Region(30)).reading,
        Reading::Value(315.)
    );
    assert_eq!(
        field.sample_on(p, Side::Element(0)).reading,
        Reading::Value(285.)
    );
    assert_eq!(field.sample_on(p, Side::Element(1)), VolumeHit::OUTSIDE);
    assert_eq!(
        field.sample([0., 0., 2.]).reading,
        Reading::None(Validity::Masked)
    );
    assert_eq!(field.sample([0.25, 0.25, 1.]).reading, Reading::Value(285.));
    let constant = mesh
        .field(
            8,
            info(),
            Association::Element,
            Samples::new(vec![2., 4., 8.]),
        )
        .unwrap();
    assert_eq!(constant.sample([0.25, 0.25, 1.]), VolumeHit::OUTSIDE);
    assert_eq!(
        constant.sample_visible(p, |id| id != 0).reading,
        Reading::Value(8.)
    );
}

#[test]
fn cut_area_excludes_the_void_and_a_duplicate_interface() {
    let (nodes, elements) = reference();
    let mesh = ElementMesh::new(1, nodes, elements).unwrap();
    for (at, n, hidden, expected) in [
        ([0., 0., 0.4], [0., 0., 1.], None, 1.5),
        ([0., 0., 0.4], [0., 0., 1.], Some(2), 0.5),
        ([0.; 3], [1., 0., 0.], None, 1.5),
        ([0.; 3], [1., 0., 0.], Some(0), 1.5),
        ([0., 0., 2.2], [0., 0., 1.], None, 0.),
    ] {
        let mut area = 0.;
        mesh.sections(
            &Plane::across(at, n).unwrap(),
            |i| Some(i) != hidden,
            |i, poly| {
                for &p in poly {
                    assert!(mesh.locate(i, p).is_some());
                }
                for edge in poly[1..].windows(2) {
                    area += length(cross(sub(edge[0], poly[0]), sub(edge[1], poly[0]))) * 0.5;
                }
            },
        )
        .unwrap();
        assert!((area - expected).abs() < 1e-9, "{area}");
    }
}

#[test]
fn a_tapered_hex_uses_the_inverse_map_not_a_bounding_box() {
    let (mut nodes, elements) = reference();
    for p in &mut nodes[11..] {
        p[0] *= 2.;
        p[1] *= 2.;
    }
    let mesh = ElementMesh::new(1, nodes, vec![elements[2]]).unwrap();
    let p = mesh.locate(0, [-0.75, 0.375, 0.5]).unwrap();
    assert!(length(sub(p.reference, [0.5, 0.25, 0.5])) < 1e-10);
    assert!(mesh.locate(0, [-1.9, 0.3, 0.1]).is_none());
}

#[test]
fn malformed_geometry_or_unbound_values_never_reach_the_sampler() {
    let (nodes, elements) = reference();
    for connectivity in [
        Connectivity::Tet([0, 1, 2, 2]),
        Connectivity::Tet([0, 2, 1, 3]),
        Connectivity::Wedge([0, 1, 2, 3, 4, 99]),
        Connectivity::Hex([7, 8, 9, 10, 11, 13, 12, 14]),
    ] {
        assert!(
            ElementMesh::new(
                0,
                nodes.clone(),
                vec![Element {
                    region: 0,
                    connectivity
                }]
            )
            .is_err()
        );
    }
    assert!(ElementMesh::new(0, nodes.clone(), vec![elements[0]; 2]).is_err());
    let mesh = ElementMesh::new(3, nodes, elements).unwrap();
    let samples = Samples::new(vec![1.; 3]);
    assert!(matches!(
        mesh.field(4, info(), Association::Element, samples.clone()),
        Err(FieldError::Revision)
    ));
    assert!(matches!(
        mesh.field(3, info(), Association::Vertex, samples),
        Err(FieldError::Length { .. })
    ));
}

/// A plate of 10 by 10 mm, the first or the last element, below `n` by `n` bricks with nodes of their own.
fn plate_under_bricks(n: u32, is_first: bool) -> ElementMesh {
    let mut nodes = Vec::new();
    let mut elements = Vec::new();
    let mut brick = |region, [x, y, z]: V3, [u, v, w]: V3| {
        let first = nodes.len() as u32;
        for z in [z, w] {
            nodes.extend([[x, y, z], [u, y, z], [u, v, z], [x, v, z]]);
        }
        elements.push(Element {
            region,
            connectivity: Connectivity::Hex(std::array::from_fn(|k| first + k as u32)),
        });
    };
    let plate = (1, [0., 0., -1.], [10., 10., 0.]);
    if is_first {
        brick(plate.0, plate.1, plate.2);
    }
    let at = |i: u32| f64::from(i) * 10. / f64::from(n);
    for (i, j) in (0..n).flat_map(|i| (0..n).map(move |j| (i, j))) {
        brick(2, [at(i), at(j), 0.], [at(i + 1), at(j + 1), 1.]);
    }
    if !is_first {
        brick(plate.0, plate.1, plate.2);
    }
    ElementMesh::new(1, nodes, elements).unwrap()
}

/// PV-FIELD-1.13, PV-FIELD-50.8
#[test]
fn a_cut_at_the_contact_of_one_large_and_many_small_elements_is_found_in_few_steps() {
    use crate::cells::clip::STEPS;
    let plane = Plane::across([0.; 3], [0., 0., 1.]).unwrap();
    for (n, is_first) in [4, 48, 96]
        .into_iter()
        .flat_map(|n| [(n, true), (n, false)])
    {
        let mesh = plate_under_bricks(n, is_first);
        let mut area = 0.;
        let mut owners = std::collections::BTreeMap::<usize, usize>::new();
        STEPS.set(0);
        mesh.sections(
            &plane,
            |_| true,
            |i, polygon| {
                let mut own = 0.;
                for edge in polygon[1..].windows(2) {
                    let [a, b] = [edge[0], edge[1]].map(|p| sub(p, polygon[0]));
                    own += length(cross(a, b)) * 0.5;
                }
                area += own;
                // Rounding leaves strips of no width along the rim.
                if own > 1e-9 {
                    *owners.entry(mesh.elements()[i].region).or_default() += 1;
                }
            },
        )
        .unwrap();
        // The lower ID owns the trace, and that of the plate has a part below each brick.
        let cells = (n * n) as usize;
        assert!((area - 100.).abs() < 1e-6, "{n}: {area}");
        let owner = if is_first { 1 } else { 2 };
        let parts = owners[&owner];
        assert!((cells..2 * cells).contains(&parts), "{n}: {parts}");
        assert_eq!(owners.len(), 1);
        assert!(STEPS.get() < 40 * cells, "{} for {cells}", STEPS.get());
    }
}
