use super::*;
use crate::field::pick::{self, Bound};
use crate::scene3d::picking::Picker;
use ecad_field::Volume;

const TAG: CellTag = CellTag {
    body: 4,
    material: Some(1),
    sides: 63,
    visible: true,
};

fn box_at(center_mm: V3) -> Cuboid {
    Cuboid {
        center_mm,
        size_mm: [1., 1., 1.],
        axes: Transform::IDENTITY.axes(),
    }
}

fn probe(scene: &Scene3dData, bound: &[Bound], point: V3) -> Option<Probe> {
    let candidates = bound.iter().filter_map(|b| b.candidate(scene, None));
    pick::probe(&mut Picker::default(), candidates, point, [0., 0., -1.]).map(|(_, p)| p)
}

#[test]
fn unsampled_sides_keep_depth_and_selection_and_hidden_cells_leave_no_hit() {
    let scene = Scene3dData::default();
    let cells = [[0.; 3], [0., 0., 1.], [2., 0., 0.]].map(box_at);
    let mesh = CellMesh::new(scene.revision(), cells.to_vec()).unwrap();
    let tags = [
        TAG,
        CellTag { body: 8, ..TAG },
        CellTag {
            visible: false,
            ..TAG
        },
    ];
    let options = Options {
        selected: Some((0, Some(5))),
        limit: 0,
        ..Options::default()
    };
    let shown = Inspection::new(&scene, &mesh, &tags, &options).unwrap();
    assert_eq!((shown.shown_sides, shown.total_sides), (1, 12));
    let outline = shown.layers[0].outlines().unwrap();
    assert_eq!(&outline.mask[10..12], &[13, 11], "no shared diagonal");
    let bound = pick::bind(&scene, &shown.layers);
    let top = probe(&scene, &bound, [0.1, 0., 5.]).unwrap();
    let hit = shown.hit(&top).unwrap();
    assert_eq!((hit.cell, hit.body, hit.side), (1, 8, Some(5)));
    assert!((hit.world_mm[2] - 1.5).abs() < 1e-8);
    assert!(probe(&scene, &bound, [1., 0., 5.]).is_none());
    assert!(probe(&scene, &bound, [2., 0., 5.]).is_none());
    let mut isolated = tags;
    isolated[1].visible = false;
    let other = Inspection::new(&scene, &mesh, &isolated, &options).unwrap();
    let bound = pick::bind(&scene, &other.layers);
    let exposed = probe(&scene, &bound, [0.1, 0., 5.]).unwrap();
    assert_eq!(other.hit(&exposed).unwrap().cell, 0);
    assert!(other.hit(&top).is_none());
    assert!(shown.legend().is_none());
}

#[test]
fn thin_rotated_internal_section_uses_original_samples_and_a_complete_polygon() {
    let scene = Scene3dData::default();
    let d = std::f64::consts::FRAC_1_SQRT_2;
    let mut foil = box_at([0.; 3]);
    foil.axes = [[d, d, 0.], [-d, d, 0.], [0., 0., 1.]];
    foil.size_mm = [2., 1., 0.001];
    let mesh = CellMesh::new(scene.revision(), vec![foil, box_at([4., 0., 0.])]).unwrap();
    let tags = [CellTag { sides: 0, ..TAG }, TAG];
    let plane = Plane::across([0.; 3], [0., 0., 1.]).unwrap();
    let options = Options {
        selected: Some((0, None)),
        mode: Mode::Aspect,
        plane: Some(plane),
        limit: 1,
        ..Options::default()
    };
    let mut shown = Inspection::new(&scene, &mesh, &tags, &options).unwrap();
    let (name, scale, stats) = shown.legend().unwrap();
    assert_eq!(name, "Aspect ratio");
    assert_eq!(scale.unit(), "");
    assert_eq!(scale.range(), (1., 2000.));
    assert_eq!(stats.valid, 2);
    assert_eq!(shown.shown_sides, 1);
    let bound = pick::bind_planes(&scene, &shown.planes);
    let mask = &shown.planes[0].layer().outlines().unwrap().mask;
    assert_eq!(mask.len(), 4);
    assert_eq!(mask.iter().filter(|m| **m >= 8).count(), 2);
    let field = mesh
        .field(scene.revision(), shown.info.clone(), shown.samples.clone())
        .unwrap();
    let reading = probe(&scene, &bound, [0.2, 0.1, 1.]).unwrap();
    let exact = field.sample(reading.world);
    let hit = shown.hit(&reading).unwrap();
    assert_eq!(reading.reading, exact.reading);
    assert_eq!(Some(hit.cell), exact.sample);
    assert_eq!(hit.side, None);
    assert!(probe(&scene, &bound, [1.2, 0., 1.]).is_none());
    shown.section(&scene, Some(plane.moved(3.))).unwrap();
    assert!(shown.planes.is_empty());
    assert!(shown.hit(&reading).is_none());
    assert_eq!(shown.layers.len(), 1);
}

#[test]
fn common_section_follows_the_lowest_visible_id_and_keeps_unassigned_materials_distinct() {
    let scene = Scene3dData::default();
    let mesh = CellMesh::new(
        scene.revision(),
        vec![box_at([0., 0., -0.5]), box_at([0., 0., 0.5])],
    )
    .unwrap();
    let options = Options {
        mode: Mode::Material(&[[2, 60, 12], [1, 6, 134]]),
        plane: Some(Plane::across([0.; 3], [0., 0., 1.]).unwrap()),
        ..Options::default()
    };
    for visible in [true, false] {
        let tags = [
            CellTag { visible, ..TAG },
            CellTag {
                material: None,
                ..TAG
            },
        ];
        let shown = Inspection::new(&scene, &mesh, &tags, &options).unwrap();
        let bound = pick::bind_planes(&scene, &shown.planes);
        let reading = probe(&scene, &bound, [0., 0., 1.]).unwrap();
        assert_eq!(shown.hit(&reading).unwrap().cell, usize::from(!visible));
        let expected = if visible {
            Reading::Value(1.)
        } else {
            Reading::None(Validity::Masked)
        };
        assert_eq!(reading.reading, expected);
        assert_eq!(shown.planes[0].layer().outlines().unwrap().mask.len(), 2);
    }
}

fn cell_plane(
    scene: &Scene3dData,
    mesh: &CellMesh,
    shown: &Inspection,
    plane: &Plane,
) -> FieldPlane {
    let field = mesh
        .field(scene.revision(), shown.info.clone(), shown.samples.clone())
        .unwrap();
    FieldPlane::cells(scene, &field, shown.scale.clone(), plane)
        .unwrap()
        .unwrap()
}

#[test]
fn a_translated_foil_keeps_its_exterior_and_both_section_probes() {
    // PV-FIELD-50.4, PV-FIELD-1.12. At this height the f32 spacing exceeds the foil thickness.
    let scene = Scene3dData::default();
    let z = 32_768.001_5;
    let mut foil = box_at([0., 0., z]);
    foil.size_mm[2] = 0.001;
    let mesh = CellMesh::new(scene.revision(), vec![foil]).unwrap();
    let plane = Plane::across(foil.center_mm, [0., 0., 1.]).unwrap();
    let options = Options {
        plane: Some(plane),
        ..Options::default()
    };
    let shown = Inspection::new(&scene, &mesh, &[TAG], &options).unwrap();
    let eye = [0.1, 0., z + 1.];
    let top = probe(&scene, &pick::bind(&scene, &shown.layers), eye).unwrap();
    assert_eq!(shown.hit(&top).unwrap().side, Some(5));
    assert!((top.world[2] - z - 0.0005).abs() < 1e-8);
    let plain = cell_plane(&scene, &mesh, &shown, &plane);
    for cut in [Arc::clone(&shown.planes[0]), Arc::new(plain)] {
        let hit = probe(&scene, &pick::bind_planes(&scene, &[cut]), eye).unwrap();
        assert_eq!(hit.sample, Some(SampleId::Cell(0)));
        assert!((hit.world[2] - z).abs() < 1e-8);
    }
}

#[test]
fn a_distant_section_keeps_its_height_and_width_with_another_cell_at_the_origin() {
    // PV-FIELD-1.12, 50.4, 50.7. A world-space f32 misses this plane by more
    // than the tolerance for a flat section and rounds both X edges to 32768.
    use ecad_field::elements::{Connectivity, Element, ElementMesh};
    let scene = Scene3dData::default();
    let x = 32_768.001;
    let z = 32_768.001_5;
    let plane = Plane::across([0., 0., z], [0., 0., 1.]).unwrap();
    let options = Options {
        plane: Some(plane),
        mode: Mode::Size,
        ..Options::default()
    };
    let mut foil = box_at([x, 0., z]);
    foil.size_mm = [0.001, 1., 0.001];
    let cells = [box_at([0.; 3]), foil];
    let mesh = CellMesh::new(scene.revision(), cells.to_vec()).unwrap();
    let shown = Inspection::new(&scene, &mesh, &[TAG; 2], &options).unwrap();
    let plain = cell_plane(&scene, &mesh, &shown, &plane);

    let nodes = cells
        .into_iter()
        .flat_map(|cell| {
            // Hex nodes use the same winding on both rings.
            let bottom = corners(&cell, 4).into_iter().rev();
            bottom.chain(corners(&cell, 5))
        })
        .collect();
    let elements = [0, 8].map(|base| Element {
        region: TAG.body,
        connectivity: Connectivity::Hex(std::array::from_fn(|i| base + i as u32)),
    });
    let mesh = ElementMesh::new(scene.revision(), nodes, elements.to_vec()).unwrap();
    let mixed = ElementInspection::mesh(&scene, &mesh, &[TAG; 2], &options).unwrap();
    for cut in [
        Arc::new(plain),
        Arc::clone(&shown.planes[0]),
        Arc::clone(&mixed.planes[0]),
    ] {
        let bound = pick::bind_planes(&scene, &[cut]);
        let hit = probe(&scene, &bound, [x, 0.1, z + 1.]).unwrap();
        assert_eq!(hit.sample, Some(SampleId::Cell(1)));
        assert!((hit.world[2] - z).abs() < 1e-8);
        assert!((hit.world[0] - x).abs() < 1e-8);
        assert!(probe(&scene, &bound, [x + 0.001, 0.1, z + 1.]).is_none());
        assert_eq!(hit.reading, Reading::Value(1.));
        assert!(
            bound[0]
                .part()
                .samples
                .samples()
                .iter()
                .all(|v| v == Reading::Value(1.))
        );
    }
}

#[test]
fn mismatched_revisions_and_bad_side_ids_are_rejected_before_indexing() {
    let scene = Scene3dData::default();
    let mesh = CellMesh::new(scene.revision(), vec![box_at([0.; 3])]).unwrap();
    let options = Options {
        mode: Mode::Size,
        ..Options::default()
    };
    let shown = Inspection::new(&scene, &mesh, &[TAG], &options).unwrap();
    assert_eq!(shown.legend().unwrap().1.unit(), "mm");
    assert!(Inspection::new(&scene, &mesh, &[], &options).is_err());
    assert!(Inspection::new(&scene, &mesh, &[CellTag { sides: 64, ..TAG }], &options).is_err());
    let changed = scene.with_revision(mesh.revision() + 1);
    assert!(matches!(
        Inspection::new(&changed, &mesh, &[TAG], &options),
        Err(FieldError::Revision)
    ));
    assert!(pick::bind(&changed, &shown.layers).is_empty());
}

#[test]
fn parent_shape_functions_supply_the_pick_even_on_unsampled_sides() {
    check_parent(0., 1.);
}

#[test]
fn translated_thin_elements_keep_their_top_face_and_section_values() {
    // PV-FIELD-50.7 and 50.8. Both faces would round to 32768 in world-space f32.
    check_parent(32_768. + 1. / 2048., 1. / 2048.);
}

fn check_parent(base: f64, height: f64) {
    use ecad_field::elements::{Association, Connectivity, Element, ElementMesh};
    let scene = Scene3dData::default();
    let element = Element {
        region: TAG.body,
        connectivity: Connectivity::Hex([0, 1, 2, 3, 4, 5, 6, 7]),
    };
    let nodes = [base, base + height]
        .into_iter()
        .flat_map(|z| [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[x, y]| [x, y, z]))
        .collect();
    let mesh = ElementMesh::new(scene.revision(), nodes, vec![element]).unwrap();
    let options = Options {
        limit: 0,
        ..Options::default()
    };
    let geometry = ElementInspection::mesh(&scene, &mesh, &[TAG], &options).unwrap();
    assert_eq!((geometry.shown_sides, geometry.total_sides), (0, 6));
    assert!(geometry.legend().is_none());
    let scale = ColorScale::linear(0., 1.).unwrap();
    // x*y*z differs from linear interpolation across a rendered diagonal.
    let samples = Samples::new(vec![0., 0., 0., 0., 0., 0., 1., 0.]);
    let info = FieldInfo {
        id: "shape".into(),
        name: "Shape function".into(),
        ..FieldInfo::default()
    };
    let field = mesh
        .field(scene.revision(), info, Association::Vertex, samples)
        .unwrap();
    // PV-FIELD-50.7. The field has no unit, and a scale in another one would mislabel it.
    let wrong = scale.clone().with_unit("W");
    let refused = ElementInspection::new(&scene, &field, &[TAG], &options, &wrong);
    assert!(matches!(refused, Err(FieldError::Range)));
    let mut view = ElementInspection::new(&scene, &field, &[TAG], &options, &scale).unwrap();
    let eye = [0.25, 0.5, base + height + 1.];
    let top = probe(&scene, &pick::bind(&scene, &view.layers), eye).unwrap();
    assert!((top.world[2] - (base + height)).abs() < 1e-8);
    let hit = view.hit(&top).unwrap();
    assert_eq!(
        (hit.location.element, hit.location.region, hit.face),
        (0, TAG.body, Some(1))
    );
    assert_eq!(hit.reading, Reading::Value(0.125));
    assert_eq!(top.reading, hit.reading);
    assert_eq!(top.sample, Some(SampleId::Cell(0)));
    let middle = base + height * 0.5;
    let plane = Plane::across([0., 0., middle], [0., 0., 1.]).unwrap();
    view.section(&scene, Some(plane)).unwrap();
    let cut = probe(&scene, &pick::bind_planes(&scene, &view.planes), eye).unwrap();
    assert!((cut.world[2] - middle).abs() < 1e-8);
    assert_eq!(view.hit(&cut).unwrap().reading, Reading::Value(0.0625));
    assert_eq!(cut.reading, Reading::Value(0.0625));
    view.section(&scene, None).unwrap();
    assert!(view.hit(&cut).is_none());
    assert_eq!(view.hit(&top).unwrap(), hit);
    assert!(
        view.hit(&Probe {
            primitive: u32::MAX,
            ..top
        })
        .is_none()
    );
    assert!(
        ElementInspection::mesh(&scene, &mesh, &[CellTag { body: 0, ..TAG }], &options).is_err()
    );
}
