//! Corner cases of the board model: pad margins, bounds, angles that are not finite and nets.
use ecad_model::board::*;
use ecad_model::geometry::*;
use ecad_model::layer::*;

fn pad(shape: PadShape, w: f64, h: f64) -> Pad {
    Pad {
        shape,
        size: Size::new(mm(w), mm(h)),
        ..Pad::default()
    }
}

fn grown(p: &Pad, margin: f64) -> Vec<Polygon> {
    p.placed_polygons(&p.surface_geometry(Side::Top), mm(margin))
}

#[test]
fn an_angle_that_is_not_finite_counts_as_zero() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mk = |rotation: f64, slot_rotation: f64| {
            let mut p = pad(PadShape::Rect, 2.0, 1.0);
            p.position = Point::from_mm(10.0, 10.0);
            p.rotation = rotation;
            p.drill = Some(Drill {
                diameter: mm(0.5),
                slot_length: Some(mm(1.5)),
                slot_rotation,
                offset: Point::from_mm(0.2, 0.0),
                ..Drill::default()
            });
            p
        };
        let good = mk(0.0, 0.0);
        let hole = |p: &Pad| p.drill.unwrap().contour(p.position, p.rotation);
        for p in [mk(bad, 0.0), mk(0.0, bad), mk(bad, bad)] {
            assert_eq!(grown(&p, 0.0), grown(&good, 0.0));
            assert_eq!(hole(&p), hole(&good));
            let board = |p: Pad| Board {
                pads: vec![p],
                ..Board::default()
            };
            assert_eq!(board(p.clone()).bbox(), board(good.clone()).bbox());
            let land = PadCopper {
                shape: PadShape::Rect,
                size: Size::new(mm(1.0), mm(0.1)),
                offset: Point::from_mm(0.2, 0.0),
            };
            assert!(land.within_hole(&p.drill.unwrap()));
        }
        // A finite slot angle still counts on a pad whose own angle is not.
        assert_eq!(hole(&mk(bad, 90.0)), hole(&mk(0.0, 90.0)));
        let part = |rotation| Component {
            position: Point::from_mm(10.0, 10.0),
            rotation,
            ..Component::default()
        };
        let p = Point::from_mm(1.0, 2.0);
        assert_eq!(part(bad).local_to_board(p), part(0.0).local_to_board(p));
        assert_eq!(part(bad).board_to_local(p), part(0.0).board_to_local(p));
    }
}
