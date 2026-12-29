//! Inspect the same mixed mesh natively and in an offline WebAssembly runtime.
//! This uses the viewer's own camera-ray picker without a graphics context.
use ecad_field::{
    ColorScale, FieldError, FieldInfo, Plane, Reading, Samples, V3, Validity, Volume,
    elements::{Association, Connectivity, Element, ElementMesh, Side},
};
use ecad_scene::{
    Scene3dData,
    field::{
        Probe,
        inspection::{CellTag, ElementInspection, Mode, Options},
    },
    internal::{Picker, field},
};

fn tag(body: usize, sides: u8) -> CellTag {
    CellTag {
        body,
        sides,
        material: Some(body),
        visible: true,
    }
}

fn probe(scene: &Scene3dData, bounds: &[field::Bound], origin: V3) -> Option<Probe> {
    let surfaces = bounds.iter().filter_map(|b| b.candidate(scene, None));
    field::probe(&mut Picker::default(), surfaces, origin, [0., 0., -1.]).map(|(_, p)| p)
}

fn main() -> Result<(), FieldError> {
    let scene = Scene3dData::default();
    // The base and prism have independent nodes at z=1. The tet and prism
    // share their nodes at z=2. A quarter turn around Z keeps the planes level.
    let base = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]];
    let tri = [base[0], base[1], base[3]];
    let mut nodes = Vec::new();
    for (ring, z) in [
        (&base[..], 0.),
        (&base[..], 1.),
        (&tri[..], 1.),
        (&tri[..], 2.),
    ] {
        nodes.extend(ring.iter().map(|&[x, y]| [-y, x, z]));
    }
    nodes.push([0., 0., 3.]);
    let elements = [
        Connectivity::Hex([0, 1, 2, 3, 4, 5, 6, 7]),
        Connectivity::Wedge([8, 9, 10, 11, 12, 13]),
        Connectivity::Tet([11, 12, 13, 14]),
    ]
    .map(|connectivity| Element {
        region: usize::from(!matches!(connectivity, Connectivity::Hex(_))),
        connectivity,
    });
    let mesh = ElementMesh::new(scene.revision(), nodes, elements.to_vec())?;
    let info = FieldInfo {
        id: "t".into(),
        name: "Temperature".into(),
        unit: "K".into(),
        ..FieldInfo::default()
    };
    let samples =
        Samples::from_readings(mesh.nodes_mm().iter().enumerate().map(|(i, &[x, y, z])| {
            if i < 8 {
                Reading::Value(280.)
            } else {
                Reading::Value((300. + x + 2. * y + z) as f32)
            }
        }));
    let field = mesh.field(scene.revision(), info, Association::Vertex, samples)?;
    let contact = [-0.125, 0.25, 1.];
    assert_eq!(
        field.sample(contact).reading,
        Reading::None(Validity::Missing)
    );
    assert_eq!(
        field.sample_on(contact, Side::Element(0)).reading,
        Reading::Value(280.)
    );
    assert_eq!(
        field.sample_on(contact, Side::Region(1)).reading,
        Reading::Value(301.375)
    );

    let mut tags = [tag(0, 63), tag(1, 29), tag(1, 14)];
    let plane = Plane::across(contact, [0., 0., 1.])?;
    let options = Options {
        plane: Some(plane),
        mode: Mode::Size,
        limit: 0,
        selected: Some((1, Some(2))),
        ..Options::default()
    };
    let geometry = ElementInspection::mesh(&scene, &mesh, &tags, &options)?;
    assert_eq!(geometry.legend().unwrap().1.unit(), "mm");
    assert_eq!((geometry.shown_sides, geometry.total_sides), (1, 13));
    let scale = ColorScale::linear(275., 310.)?.with_unit("K");
    let mut view = ElementInspection::new(&scene, &field, &tags, &options, &scale)?;
    let (name, _, stats) = view.legend().unwrap();
    assert_eq!((name, stats.valid), ("Temperature", 15));
    let ray = [-0.125, 0.25, 4.];
    let surface = field::bind(&scene, &view.layers);
    let pick = probe(&scene, &surface, ray).unwrap();
    let hit = view.hit(&pick).unwrap();
    assert_eq!((hit.location.element, hit.face), (2, Some(2)));
    assert_eq!(hit.reading, Reading::Value(303.));
    let section = field::bind_planes(&scene, &view.planes);
    let jump = probe(&scene, &section, ray).unwrap();
    assert_eq!(
        view.hit(&jump).unwrap().reading,
        Reading::None(Validity::Missing)
    );
    // The triangle only covers half of the square. Its other half remains valid.
    let corner = [-0.75, 0.75, 4.];
    let exposed = probe(&scene, &section, corner).unwrap();
    assert_eq!(exposed.reading, Reading::Value(280.));
    assert_eq!(view.hit(&exposed).unwrap().reading, exposed.reading);
    view.section(&scene, Some(plane.moved(0.5)))?;
    assert!(view.hit(&jump).is_none());
    let section = field::bind_planes(&scene, &view.planes);
    assert!(probe(&scene, &section, corner).is_none());
    let inside = view.hit(&probe(&scene, &section, ray).unwrap()).unwrap();
    assert_eq!(
        (inside.location.element, inside.face, inside.reading),
        (1, None, Reading::Value(301.875))
    );
    tags[0].visible = false;
    let isolated = ElementInspection::new(&scene, &field, &tags, &options, &scale)?;
    let section = field::bind_planes(&scene, &isolated.planes);
    assert_eq!(
        probe(&scene, &section, ray).unwrap().reading,
        Reading::Value(301.375)
    );
    assert!(probe(&scene, &field::bind(&scene, &isolated.layers), corner).is_none());
    Ok(())
}
