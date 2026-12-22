//! Copper pours of the demo board: the zone outline less a clearance around everything on
//! another net, with thermal reliefs on the pads of its own net.

use ecad_model::board::Board;
use ecad_model::geometry::{Contour, Coord, Point, Polygon, Shape, mm};
use ecad_model::layer::Layer;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

type Ring = Vec<[f64; 2]>;

const TOLERANCE: f64 = 5_000.0;

fn ring(contour: &Contour) -> Ring {
    let mut out: Ring = contour
        .flatten(TOLERANCE)
        .iter()
        .map(|p| [p.x as f64, p.y as f64])
        .collect();
    if contour.signed_area() < 0.0 {
        out.reverse();
    }
    out
}

fn circle(center: Point, radius: Coord) -> Ring {
    ring(&Contour::circle(center, radius))
}

/// A track widened by `margin` on every side: two discs and the band between them.
fn track(start: Point, end: Point, half: Coord) -> Vec<Ring> {
    let length = start.distance(end).max(1.0);
    let normal = Point::from_f64(
        -((end.y - start.y) as f64) / length * half as f64,
        (end.x - start.x) as f64 / length * half as f64,
    );
    let corner = |p: Point, s: Coord| Point::new(p.x + s * normal.x, p.y + s * normal.y);
    let band = Contour::from_points(&[
        corner(start, 1),
        corner(end, 1),
        corner(end, -1),
        corner(start, -1),
    ]);
    vec![circle(start, half), circle(end, half), ring(&band)]
}

/// The copper of a pour of `net` inside `outline` on `layer`. Areas that reach no pad or via of
/// the net are left out.
pub fn fill(board: &Board, layer: Layer, net: Option<usize>, outline: &Contour) -> Vec<Polygon> {
    let clearance = mm(0.25);
    let mut cut: Vec<Ring> = Vec::new();
    let mut spokes: Vec<Ring> = Vec::new();
    let mut anchors: Vec<Point> = Vec::new();
    for pad in &board.pads {
        let Some(copper) = pad.copper_on(layer) else {
            continue;
        };
        for polygon in pad.placed_polygons(&copper, clearance) {
            cut.push(ring(&polygon.outline));
        }
        if pad.net == net {
            let reach = copper.size.width.max(copper.size.height) / 2 + clearance * 2;
            for (x, y) in [(1, 0), (0, 1)] {
                let tip = |s: Coord| Point::new(s * x * reach, s * y * reach);
                let place = |p: Point| {
                    let p = p.rotated(Point::ZERO, pad.rotation);
                    Point::new(p.x + pad.position.x, p.y + pad.position.y)
                };
                let [_, _, band] =
                    <[Ring; 3]>::try_from(track(place(tip(-1)), place(tip(1)), mm(0.2)))
                        .unwrap_or_default();
                spokes.push(band);
            }
            anchors.push(pad.position);
        }
    }
    for hole in &board.holes {
        cut.push(circle(hole.position, hole.drill.diameter / 2 + mm(0.5)));
    }
    let foreign = |other: Option<usize>| other != net;
    for t in board.tracks.iter().filter(|t| t.layer == layer) {
        if let Shape::Line { start, end } = t.shape
            && foreign(t.net)
        {
            cut.extend(track(start, end, t.width / 2 + clearance));
        }
    }
    for via in &board.vias {
        if foreign(via.net) {
            cut.push(circle(via.position, via.diameter / 2 + clearance));
        } else {
            anchors.push(via.position);
        }
    }
    // Spokes may not cross the clearance of another net.
    let others: Vec<Ring> = board
        .pads
        .iter()
        .filter(|p| foreign(p.net))
        .filter_map(|p| Some((p, p.copper_on(layer)?)))
        .flat_map(|(p, copper)| p.placed_polygons(&copper, clearance))
        .map(|p| ring(&p.outline))
        .chain(
            board
                .tracks
                .iter()
                .filter(|t| t.layer == layer && foreign(t.net))
                .filter_map(|t| match t.shape {
                    Shape::Line { start, end } => Some(track(start, end, t.width / 2 + clearance)),
                    _ => None,
                })
                .flatten(),
        )
        .collect();
    let area = vec![ring(outline)];
    let rule = FillRule::NonZero;
    let poured = area.overlay(&cut, OverlayRule::Difference, rule);
    let spokes = spokes.overlay(&others, OverlayRule::Difference, rule);
    poured
        .overlay(&spokes, OverlayRule::Union, rule)
        .into_iter()
        .map(|rings| {
            let mut contours = rings.into_iter().map(|ring: Ring| {
                let points: Vec<Point> = ring.iter().map(|p| Point::from_f64(p[0], p[1])).collect();
                Contour::from_points(&points)
            });
            Polygon {
                outline: contours.next().unwrap_or_default(),
                holes: contours.collect(),
            }
        })
        .filter(|p| p.outline.signed_area().abs() > 1e11 && anchors.iter().any(|a| near(p, *a)))
        .collect()
}

/// Whether a pad or via centre lies on the polygon.
fn near(polygon: &Polygon, point: Point) -> bool {
    let inside = |contour: &Contour| {
        let points = contour.flatten(TOLERANCE);
        let mut inside = false;
        for (i, a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            if (a.y > point.y) != (b.y > point.y) {
                let x = (b.x - a.x) as f64 * (point.y - a.y) as f64 / (b.y - a.y) as f64;
                if (point.x as f64) < a.x as f64 + x {
                    inside = !inside;
                }
            }
        }
        inside
    };
    inside(&polygon.outline) && !polygon.holes.iter().any(inside)
}
