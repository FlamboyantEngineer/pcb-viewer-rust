//! SVG that every XML reader takes, and that shows what the meshes show.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{Bounds, DrawLayer, Drawing, Item, LayerKind, Prim, Pt, Rgba, point_in_ring};
use ecad_model::Board;
use ecad_model::board::Graphic;
use ecad_model::geometry::{Contour, Point, Shape, Stroke, mm};
use ecad_model::layer::Layer;
use ecad_svg::{PcbOptions, render_board, render_drawing};

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn copper(shape: Shape, clear: bool) -> Graphic {
    Graphic {
        layer: Layer::TOP_COPPER,
        shape,
        stroke: Stroke {
            width: -1,
            ..Stroke::default()
        },
        filled: true,
        component: None,
        net: None,
        clear,
        keepout: None,
        id: None,
    }
}

/// An element of the document: name, attributes, children.
struct Node<'a> {
    name: &'a str,
    attributes: &'a str,
    children: Vec<Node<'a>>,
}

impl<'a> Node<'a> {
    fn get(&self, key: &str) -> Option<&'a str> {
        let at = self.attributes.find(&format!(" {key}=\""))? + key.len() + 3;
        self.attributes[at..].split('"').next()
    }

    fn number(&self, key: &str) -> f32 {
        self.get(key).and_then(|v| v.parse().ok()).unwrap_or(0.0)
    }

    fn depth(&self) -> usize {
        1 + self.children.iter().map(Node::depth).max().unwrap_or(0)
    }

    fn find(&self, name: &str, key: &str, value: &str) -> Option<&Node<'a>> {
        if self.name == name && self.get(key) == Some(value) {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(name, key, value))
    }
}

/// The tree of a document without text nodes.
fn parse(svg: &str) -> Node<'_> {
    let mut open: Vec<Node<'_>> = vec![Node {
        name: "",
        attributes: "",
        children: vec![],
    }];
    for tag in svg.split('<').skip(1) {
        let tag = &tag[..tag.find('>').expect("a closed tag")];
        if tag.starts_with('/') {
            let done = open.pop().expect("an open element");
            open.last_mut().expect("a parent").children.push(done);
            continue;
        }
        let end = tag.find(' ').unwrap_or(tag.len());
        let node = Node {
            name: &tag[..end],
            attributes: &tag[end..],
            children: vec![],
        };
        if tag.ends_with('/') {
            open.last_mut().expect("a parent").children.push(node);
        } else {
            open.push(node);
        }
    }
    assert_eq!(open.len(), 1);
    open.remove(0).children.remove(0)
}

fn rings(d: &str) -> Vec<Vec<Pt>> {
    d.split('M')
        .skip(1)
        .map(|r| {
            r.trim_end_matches('Z')
                .split('L')
                .map(|q| {
                    let (x, y) = q.split_once(' ').expect("two numbers");
                    [x.parse().expect("x"), y.parse().expect("y")]
                })
                .collect()
        })
        .collect()
}

/// The last colour painted at `at` below `node` (masks of black on white, circles and
/// filled paths), as a renderer would.
fn painted(root: &Node<'_>, node: &Node<'_>, at: Pt) -> Option<String> {
    match node.name {
        "circle" => {
            let d = (at[0] - node.number("cx")).hypot(at[1] - node.number("cy"));
            (d < node.number("r")).then(|| node.get("fill").expect("a fill").to_owned())
        }
        "path" => {
            let inside = rings(node.get("d").expect("a path"));
            let inside = inside.iter().filter(|r| point_in_ring(r, at)).count() % 2 == 1;
            inside.then(|| node.get("fill").expect("a fill").to_owned())
        }
        "rect" => Some(node.get("fill").expect("a fill").to_owned()),
        "g" => {
            if let Some(m) = node.get("mask") {
                let id = m.trim_start_matches("url(#").trim_end_matches(')');
                let mask = root.find("mask", "id", id).expect("the mask");
                let mut shade = mask.children.iter().filter_map(|c| painted(root, c, at));
                if shade.next_back().as_deref() == Some("#000000") {
                    return None;
                }
            }
            node.children
                .iter()
                .filter_map(|c| painted(root, c, at))
                .next_back()
        }
        _ => None,
    }
}

fn copper_at(root: &Node<'_>, at: Pt) -> bool {
    let layer = root.find("g", "data-layer", "top_copper").expect("copper");
    painted(root, layer, [at[0], -at[1]]).is_some()
}

/// A pour, then for each pad its clearance and the pad in it: ordinary Gerber order.
#[test]
fn a_pad_after_its_clearance_many_times_stays_shallow() {
    let mut b = Board::default();
    b.outlines.push(Contour::rect(Point::ZERO, p(90.0, 60.0)));
    b.graphics.push(copper(
        Shape::Rect {
            min: Point::ZERO,
            max: p(90.0, 60.0),
            corner_radius: 0,
        },
        false,
    ));
    let pads = 600;
    let place = |i: usize| (1.5 + 3.0 * (i % 30) as f64, 1.5 + 3.0 * (i / 30) as f64);
    for i in 0..pads {
        let (x, y) = place(i);
        for (r, clear) in [(1.0, true), (0.6, false)] {
            let shape = Shape::Circle {
                center: p(x, y),
                radius: mm(r),
            };
            b.graphics.push(copper(shape, clear));
        }
    }
    let svg = render_board(&b, &PcbOptions::default());
    let root = parse(&svg);
    assert!(root.depth() <= 16, "{} deep", root.depth());
    for i in (0..pads).step_by(149).chain([pads - 1]) {
        let (x, y) = place(i);
        let (x, y) = (x as f32, y as f32);
        assert!(copper_at(&root, [x, y]), "pad {i}");
        assert!(!copper_at(&root, [x + 0.8, y]), "clearance {i}");
        assert!(copper_at(&root, [x + 1.4, y + 1.4]), "pour {i}");
    }
}

/// Every number of runs, with items after the last clear one and without: the document
/// paints what drawing the items one after another paints.
#[test]
fn runs_of_clear_items_erase_only_what_came_before() {
    for n in 1..24 {
        let mut b = Board::default();
        b.outlines.push(Contour::rect(p(-9.0, -9.0), p(9.0, 9.0)));
        // Smaller and smaller discs about one point, dark and clear in turn.
        let radius = |i: usize| 8.0 * (n - i) as f64 / n as f64;
        for i in 0..n {
            let shape = Shape::Circle {
                center: Point::ZERO,
                radius: mm(radius(i)),
            };
            b.graphics.push(copper(shape, i % 2 == 1));
        }
        let svg = render_board(&b, &PcbOptions::default());
        let root = parse(&svg);
        for i in 0..n {
            let r = (radius(i) - 4.0 / n as f64) as f32;
            assert_eq!(
                copper_at(&root, [r, 0.0]),
                i % 2 == 0,
                "{n} discs, ring {i}"
            );
        }
    }
}

fn drawing(items: Vec<Item>) -> Drawing {
    let mut d = board_drawing(&Board::default(), &BoardOptions::default());
    let red = Rgba::hex(0xff_0000);
    let mut l = DrawLayer::new("top_copper", "c", LayerKind::Copper, red, true);
    l.items = items;
    d.layers = vec![l];
    d
}

fn body(items: Vec<Item>) -> String {
    let svg = render_drawing(&drawing(items), &|_| true);
    let at = svg.find("<g data-layer").expect("the layer");
    svg[at..].to_owned()
}

/// What the meshes draw as a dot is a dot here, not an element that is never rendered.
#[test]
fn dots_are_written_so_that_they_are_drawn() {
    let circle = |radius, width| {
        body(vec![Item::new(Prim::Circle {
            center: [1.0, 1.0],
            radius,
            width,
        })])
    };
    let dot = circle(0.0, 0.5);
    assert!(
        dot.contains(r##"<circle cx="1" cy="-1" r="0.25" fill="#ff0000"/>"##),
        "{dot}"
    );
    for (radius, width) in [(0.0, 0.0), (-1.0, 0.0), (-1.0, 0.5), (f32::NAN, 0.0)] {
        let none = circle(radius, width);
        assert!(!none.contains("<circle"), "{none}");
    }
    let line = |points: Vec<Pt>, width, closed| {
        body(vec![Item::new(Prim::Stroke {
            points,
            width,
            closed,
        })])
    };
    let point = line(vec![[1.0, 1.0]], 0.5, false);
    assert!(point.contains(r#"d="M1 -1L1 -1""#), "{point}");
    let point = line(vec![[1.0, 1.0]], 0.5, true);
    assert!(point.contains(r#"d="M1 -1Z""#), "{point}");
    for bad in [
        line(vec![[1.0, 1.0], [2.0, 1.0]], -1.0, false),
        line(vec![[1.0, f32::NAN], [2.0, 1.0]], 0.5, false),
        line(vec![[1.0, f32::INFINITY], [2.0, 1.0]], 0.5, false),
    ] {
        assert!(!bad.contains("<path"), "{bad}");
    }
}

/// A fill that a caller put in a drawing covers what the meshes cover.
#[test]
fn crossing_and_overlapping_rings_are_filled_by_the_common_rule() {
    let square = |x: f32, y: f32, w: f32| vec![[x, y], [x + w, y], [x + w, y + w], [x, y + w]];
    let star: Vec<Pt> = (0..5)
        .map(|i| {
            let a = (90.0 + 144.0 * i as f32).to_radians();
            [5.0 + 4.0 * a.cos(), 5.0 + 4.0 * a.sin()]
        })
        .collect();
    for (rings, points) in [
        (
            vec![vec![[0.0, 0.0], [4.0, 2.0], [4.0, 0.0], [0.0, 2.0]]],
            vec![([0.3, 1.0], true), ([3.7, 1.0], true), ([2.0, 0.2], false)],
        ),
        (vec![star], vec![([5.1, 5.0], true), ([5.0, 1.5], false)]),
        (
            vec![
                square(0.0, 0.0, 9.0),
                square(2.0, 2.0, 4.0),
                square(4.0, 4.0, 4.0),
            ],
            vec![([5.1, 5.0], false), ([3.1, 3.0], false), ([1.1, 1.0], true)],
        ),
        (
            vec![square(0.0, 0.0, 5.0), square(3.0, 1.0, 4.0)],
            vec![([4.1, 2.0], false), ([6.1, 2.0], false), ([1.1, 1.0], true)],
        ),
    ] {
        let d = drawing(vec![Item::new(Prim::Fill { rings })]);
        let svg = render_drawing(&d, &|_| true);
        let root = parse(&svg);
        for (at, want) in points {
            assert_eq!(copper_at(&root, at), want, "{at:?}: {svg}");
        }
    }
}

/// A frame without a size still gives a `viewBox` that can be shown.
#[test]
fn the_picture_always_has_a_size() {
    let mut d = drawing(vec![]);
    for frame in [
        Bounds {
            min: [2.0, 2.0],
            max: [1.0, 2.0],
        },
        Bounds::EMPTY,
        Bounds {
            min: [f32::NAN; 2],
            max: [1.0; 2],
        },
    ] {
        d.frame = frame;
        let svg = render_drawing(&d, &|_| true);
        let root = parse(&svg);
        let view: Vec<f32> = root
            .get("viewBox")
            .expect("a view")
            .split(' ')
            .map(|v| v.parse().expect("a number"))
            .collect();
        assert!(view[2] > 0.0 && view[3] > 0.0, "{frame:?}: {view:?}");
        assert!(view.iter().all(|v| v.is_finite()), "{frame:?}: {view:?}");
    }
}
