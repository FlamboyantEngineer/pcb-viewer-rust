use super::*;
use crate::geometry::{add, scaled};
use crate::{ArrowLength, FrameId};

const AXES: [V3; 3] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

fn info() -> FieldInfo {
    FieldInfo {
        id: "temperature".into(),
        name: "Temperature".into(),
        unit: "K".into(),
        frame: FrameId::default(),
    }
}

fn slab(x: f64, width: f64) -> Cuboid {
    Cuboid {
        center_mm: [x, 0., 0.],
        size_mm: [width, 2., 2.],
        axes: AXES,
    }
}

#[test]
fn linear_solution_holds_its_cell_centre_value_up_to_a_contact() {
    let cells = vec![slab(0.5, 1.), slab(2., 2.), slab(3.25, 0.5), slab(5., 1.)];
    let linear = |x: f64| (300. + 4. * x) as f32;
    let values = Samples::from_readings(cells.iter().enumerate().map(|(i, c)| match i {
        2 => Reading::Value(400.),
        3 => Reading::None(Validity::Masked),
        _ => Reading::Value(linear(c.center_mm[0])),
    }));
    let mesh = CellMesh::new(7, cells).unwrap();
    let field = mesh.field(7, info(), values).unwrap();
    for x in [0.5, 2.] {
        assert_eq!(field.sample([x, 0., 0.]).reading, Reading::Value(linear(x)));
    }
    let contact = field.sample([3., 0., 0.]);
    assert_eq!(contact.sample, Some(1));
    assert_eq!(contact.reading, Reading::Value(308.));
    assert!(!contact.interpolated);
    assert_eq!(field.sample([3.001, 0., 0.]).reading, Reading::Value(400.));
    assert_eq!(
        field.sample([5., 0., 0.]).reading,
        Reading::None(Validity::Masked)
    );
    for x in [-0.001, 4., 5.51, f64::INFINITY, f64::NAN] {
        assert_eq!(field.sample([x, 0., 0.]), VolumeHit::OUTSIDE);
    }
    assert_eq!(field.interpolation(), Interpolation::Nearest);
}

#[test]
fn rotated_blocks_preserve_world_vectors_and_turn_local_arrows_once() {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    let axes = [[s, s, 0.], [-s, s, 0.], [0., 0., 1.]];
    let cell = Cuboid {
        center_mm: [15., -9., 1.],
        axes,
        size_mm: [6., 1., 2.],
    };
    let mesh = CellMesh::new(2, vec![slab(0., 2.), cell]).unwrap();
    let point = |x, y| add(cell.center_mm, add(scaled(axes[0], x), scaled(axes[1], y)));
    assert_eq!(mesh.cell_at(point(3., 0.5)), Some(1));
    assert_eq!(mesh.cell_at(point(1., 0.51)), None);
    let info = FieldInfo {
        id: "flux".into(),
        name: "Heat flux".into(),
        unit: "W/m²".into(),
        ..info()
    };
    let values = Samples::new(vec![[0.; 3], [2., 0., 0.]]);
    let world = mesh.field(2, info.clone(), values.clone()).unwrap();
    assert_eq!(
        world.sample(point(-2., 0.)).reading,
        Reading::Value([2., 0., 0.])
    );
    let local = mesh.local_vectors(2, info, values).unwrap();
    let expected = std::f32::consts::SQRT_2;
    assert_eq!(
        local.sample(point(2., 0.)).reading,
        Reading::Value([expected, expected, 0.])
    );
    let arrows = local
        .arrows(&ArrowStyle::new(ArrowLength::Direction, 1., 0.))
        .unwrap();
    assert_eq!(arrows.items.len(), 1);
    let arrow = arrows.items[0];
    assert_eq!(arrow.sample, 1);
    assert_eq!(arrow.at, cell.center_mm);
    assert!(length(sub(arrow.vector, axes[0])) < 1e-6);
    assert!((arrow.magnitude - 2.).abs() < 1e-6);
}

#[test]
fn a_partial_shared_face_is_painted_only_once_with_the_lowest_id() {
    let top = Cuboid {
        center_mm: [0.5, 0., 1.],
        size_mm: [1., 2., 2.],
        axes: AXES,
    };
    let bottom = Cuboid {
        center_mm: [0., 0., -1.],
        size_mm: [2.; 3],
        axes: AXES,
    };
    let mesh = CellMesh::new(1, vec![top, bottom]).unwrap();
    let [a, b, c, d] = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 0.], [-1., 1., 0.]];
    let mut areas = [0.; 2];
    for piece in mesh.clip([[a, b, c], [a, c, d]]).unwrap() {
        let [p, q, r] = piece.corners;
        let center = scaled(add(add(p, q), r), 1. / 3.);
        assert_eq!(mesh.cell_at(center), Some(piece.cell));
        areas[piece.cell] += 0.5 * length(cross(sub(q, p), sub(r, p)));
    }
    assert!(areas.into_iter().all(|area| (area - 2.).abs() < 1e-10));
}

#[test]
fn invalid_geometry_metadata_and_frames_are_refused_before_display() {
    let good = slab(0., 2.);
    let mut invalid = good;
    invalid.axes.swap(0, 1);
    assert_eq!(
        CellMesh::new(0, vec![invalid]).unwrap_err(),
        FieldError::Transform
    );
    invalid.axes = AXES;
    invalid.axes[0][1] = 0.001;
    assert_eq!(
        CellMesh::new(0, vec![invalid]).unwrap_err(),
        FieldError::Transform
    );
    assert_eq!(CellMesh::new(0, Vec::new()).unwrap_err(), FieldError::Size);
    assert_eq!(
        CellMesh::new(0, vec![good, slab(1., 1.)]).unwrap_err(),
        FieldError::Range
    );
    for width in [0., -1., f64::NAN, f64::INFINITY] {
        assert_eq!(
            CellMesh::new(0, vec![slab(0., width)]).unwrap_err(),
            FieldError::Size
        );
    }
    let mesh = CellMesh::new(4, vec![good]).unwrap();
    let values = Samples::new(vec![1.]);
    assert_eq!(
        mesh.field(5, info(), values.clone()).unwrap_err(),
        FieldError::Revision
    );
    let wrong = mesh.field(4, info(), Samples::new(vec![1., 2.]));
    assert_eq!(
        wrong.unwrap_err(),
        FieldError::Length {
            expected: 1,
            got: 2
        }
    );
    let bad = mesh.field(4, info(), Samples::new(vec![f32::NAN]));
    assert_eq!(bad.unwrap_err(), FieldError::Range);
    for metadata in [
        FieldInfo {
            id: String::new(),
            ..info()
        },
        FieldInfo {
            unit: "K\n".into(),
            ..info()
        },
        FieldInfo {
            frame: FrameId {
                time: Some(f64::NAN),
                ..FrameId::default()
            },
            ..info()
        },
    ] {
        assert_eq!(
            mesh.field(4, metadata, values.clone()).unwrap_err(),
            FieldError::Range
        );
    }
}
