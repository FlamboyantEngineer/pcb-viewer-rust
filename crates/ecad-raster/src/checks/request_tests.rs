//! All checks on one board that has something for each to find.

use std::collections::BTreeSet;

use ecad_model::board::{Component, Graphic, KeepOut, Net, Track, Via, ViaProtection, Zone};
use ecad_model::geometry::{Contour, Point, Shape, Stroke, mm};
use ecad_model::layer::LayerSpan;
use ecad_model::{Board, Layer, Side};

use crate::checks::*;
use crate::raster::tests::slot_board;
use crate::{BoardRenderer, FrameSpec, Image};

/// [`slot_board`] with a part over the trace, a keep-out on it, a trace of another net under it
/// and a layer change with a return via.
fn busy_board() -> Board {
    let mut b = slot_board();
    b.nets.push(Net {
        name: "OTHER".into(),
        class: None,
    });
    let line = |x0, y0, x1, y1| Shape::Line {
        start: Point::from_mm(x0, y0),
        end: Point::from_mm(x1, y1),
    };
    let track = |shape, net| Track {
        layer: Layer::BOTTOM_COPPER,
        width: mm(0.4),
        shape,
        net: Some(net),
        component: None,
    };
    b.tracks.push(track(line(12.0, 8.0, 12.0, 12.0), 2));
    b.tracks.push(track(line(35.0, 10.0, 35.0, 13.0), 1));
    let via = |x, y, net| Via {
        position: Point::from_mm(x, y),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some(net),
        mask: Default::default(),
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
    };
    b.vias.extend([via(35.0, 10.0, 1), via(37.0, 11.0, 0)]);
    b.components.push(Component {
        designator: "L1".into(),
        ..Component::default()
    });
    let yard = |a: [f64; 2], c: [f64; 2]| Graphic {
        layer: Layer::Courtyard(Side::Top),
        shape: line(a[0], a[1], c[0], c[1]),
        stroke: Stroke {
            width: mm(0.1),
            ..Stroke::default()
        },
        filled: false,
        component: Some(0),
        net: None,
        clear: false,
        keepout: None,
    };
    let corners = [[24.0, 8.0], [28.0, 8.0], [28.0, 11.0], [24.0, 11.0]];
    for i in 0..4 {
        b.graphics.push(yard(corners[i], corners[(i + 1) % 4]));
    }
    b.zones.push(Zone {
        layer: Layer::TOP_COPPER,
        net: None,
        outline: Contour::rect(Point::from_mm(30.0, 9.0), Point::from_mm(32.0, 12.0)),
        holes: Vec::new(),
        fill: Vec::new(),
        priority: 0,
        keepout: Some(KeepOut::ALL),
        component: None,
        name: None,
    });
    b
}

fn requests(frame: &FrameSpec) -> [Request; 6] {
    let frame = frame.clone();
    [
        Request::ReturnPath(ReturnPathRequest {
            frame: frame.clone(),
            nets: BTreeSet::from([1]),
            signal_layers: Some(vec![Layer::TOP_COPPER]),
            reference_nets: Some(BTreeSet::from([0])),
            ..ReturnPathRequest::default()
        }),
        Request::Crosstalk(CrosstalkRequest {
            frame: frame.clone(),
            ..CrosstalkRequest::default()
        }),
        Request::Edge(EdgeRequest {
            frame: frame.clone(),
            ..EdgeRequest::default()
        }),
        Request::Courtyards(CourtyardRequest {
            frame: frame.clone(),
            ..CourtyardRequest::default()
        }),
        Request::Keepouts(KeepoutRequest {
            frame: frame.clone(),
            ..KeepoutRequest::default()
        }),
        Request::Compare(CompareRequest {
            frame,
            a: MaskSpec {
                nets: Some(BTreeSet::from([1])),
                ..MaskSpec::default()
            },
            b: MaskSpec {
                layers: Some(vec![Layer::BOTTOM_COPPER]),
                ..MaskSpec::default()
            },
            no_images: false,
        }),
    ]
}

fn close_to(image: &Image, [r, g, b]: [u8; 3]) -> usize {
    let (pixels, _) = image.rgba.as_chunks::<4>();
    pixels
        .iter()
        .filter(|p| p[0].abs_diff(r) < 6 && p[1].abs_diff(g) < 6 && p[2].abs_diff(b) < 6)
        .count()
}

/// PV-RAST-3.10: every colour a legend names is in the picture of a board that has the case.
#[test]
fn legends_name_the_colours_of_the_pictures() {
    let board = busy_board();
    let on = BoardRenderer::new(&board);
    let blue = crate::HEAT_LEGEND[4].1;
    let words: [&[(&str, [u8; 3])]; 6] = [
        &[
            ("blue", blue),
            ("uncovered trace magenta", palette::UNCOVERED),
            ("splits ringed white", palette::SPLIT),
            ("ringed cyan", palette::STITCH),
            ("plane grey", palette::PLANE),
        ],
        &[
            ("Upper copper red", palette::A),
            ("lower copper blue", palette::B),
            ("coupled copper white", palette::BOTH),
        ],
        &[("blue", blue), ("bare board dark green", palette::BOARD)],
        &[
            ("Courtyards yellow", palette::OUTLINE),
            ("under them red", palette::HIT),
            ("other copper grey", palette::OTHER_COPPER),
        ],
        &[
            ("Keep-outs yellow", palette::OUTLINE),
            ("they forbid red", palette::HIT),
            ("other copper grey", palette::OTHER_COPPER),
        ],
        &[
            ("Only A red", palette::A),
            ("only B blue", palette::B),
            ("both white", palette::BOTH),
        ],
    ];
    for (request, words) in requests(&FrameSpec::default()).iter().zip(words) {
        let out = on.check(request).unwrap();
        assert_eq!(out.images.len(), 1, "{}", out.legend);
        for (word, color) in words {
            assert!(out.legend.contains(word), "{word}: {}", out.legend);
            assert!(close_to(&out.images[0], *color) > 0, "{word}");
        }
    }
    // The trace between two holes of the plane is over a void.
    let mut board = slot_board();
    board.zones[0].fill[0].holes.push(Contour::rect(
        Point::from_mm(8.0, 9.0),
        Point::from_mm(9.0, 11.0),
    ));
    let out = BoardRenderer::new(&board)
        .check(&requests(&FrameSpec::default())[0])
        .unwrap();
    assert!(out.legend.contains("voids ringed yellow"));
    assert!(close_to(&out.images[0], palette::VOID) > 0);
    // Copper of other nets is there, but dark.
    let mut coupled = requests(&FrameSpec::default())[1].clone();
    if let Request::Crosstalk(r) = &mut coupled {
        r.nets = Some(BTreeSet::from([2]));
    }
    let board = busy_board();
    let out = BoardRenderer::new(&board).check(&coupled).unwrap();
    assert!(out.legend.contains("others dark red"));
    assert!(close_to(&out.images[0], palette::A.map(|v| v / 2)) > 0);
}

/// PV-RAST-8.1: one renderer flattens its board once for all checks and pictures, both sides
/// of a comparison and both sides of the board included.
#[test]
fn a_renderer_flattens_its_board_once() {
    use crate::raster::FLATTENED;
    use crate::{CaptureRequest, FlatBoard, ImageSpec, PictureSpec};
    let board = busy_board();
    let from = |side| ImageSpec {
        side,
        ..ImageSpec::default()
    };
    let capture = CaptureRequest {
        images: vec![from(Side::Top), from(Side::Bottom)],
        ..CaptureRequest::default()
    };
    let spec = PictureSpec {
        max_px: 300,
        ..PictureSpec::default()
    };
    let checks = requests(&FrameSpec::default());
    let before = FLATTENED.get();
    let flat = FlatBoard::default();
    let first = BoardRenderer::with_shapes(&board, flat.clone());
    let captured = first.capture(&capture).unwrap();
    let below = first.view(Side::Bottom, None, &spec).unwrap();
    let later = BoardRenderer::with_shapes(&board, flat);
    let found: Vec<_> = checks.iter().map(|c| later.check(c).unwrap()).collect();
    assert_eq!(FLATTENED.get() - before, 1);
    // And the results are those of the single calls.
    assert_eq!(captured, crate::capture(&board, &capture).unwrap());
    assert_eq!(
        below,
        crate::render_board(&board, Side::Bottom, None, &spec).unwrap()
    );
    for (request, found) in checks.iter().zip(found) {
        assert_eq!(found, BoardRenderer::new(&board).check(request).unwrap());
    }
}

/// PV-RAST-3.8: a comparison from a request is that of the two masks, and skips the picture.
#[test]
fn a_comparison_request_compares_the_two_masks() {
    let board = busy_board();
    let [.., Request::Compare(mut request)] = requests(&FrameSpec::default()) else {
        unreachable!("the last request is a comparison")
    };
    let report = compare_layers(&board, &request).unwrap();
    let mask = |side: &MaskSpec| {
        crate::render_mask(
            &board,
            &report.frame,
            &crate::ImageSpec {
                layers: side.layers.clone(),
                nets: side.nets.clone().unwrap_or_default(),
                ..crate::ImageSpec::default()
            },
        )
    };
    let masks = [mask(&request.a), mask(&request.b)];
    assert_eq!(report, compare(&report.frame, &masks[0], &masks[1]));
    request.no_images = true;
    let bare = compare_layers(&board, &request).unwrap();
    assert_eq!(bare.image.rgba, [0; 0]);
    assert_eq!(bare.iou.to_bits(), report.iou.to_bits());
    let out = BoardRenderer::new(&board).check(&Request::Compare(request));
    assert_eq!(out.unwrap().images.len(), 0);
}

/// PV-RAST-3.9: a value that cannot be used is refused by the name of its field.
#[test]
fn a_bad_value_is_refused_by_the_name_of_its_field() {
    let board = busy_board();
    let refused = |request: Request, field: &str| {
        let e = BoardRenderer::new(&board).check(&request).unwrap_err();
        assert_eq!(e.code, "invalid_request", "{field}: {e}");
        assert!(e.message.starts_with(field), "{field}: {e}");
    };
    let path = |edit: &dyn Fn(&mut ReturnPathRequest)| {
        let mut r = ReturnPathRequest {
            nets: BTreeSet::from([1]),
            ..ReturnPathRequest::default()
        };
        edit(&mut r);
        Request::ReturnPath(r)
    };
    refused(path(&|r| r.search_mm = Some(-1.0)), "searchMm");
    refused(path(&|r| r.search_mm = Some(f32::NAN)), "searchMm");
    refused(path(&|r| r.heat_scale_mm = Some(0.0)), "heatScaleMm");
    refused(path(&|r| r.signal_layers = Some(vec![])), "signalLayers");
    refused(
        path(&|r| r.reference_nets = Some(BTreeSet::new())),
        "referenceNets",
    );
    refused(path(&|r| r.frame.margin_mm = -1.0), "marginMm");
    refused(path(&|r| r.frame.max_height = 0), "maxHeight");
    refused(
        Request::Crosstalk(CrosstalkRequest {
            distance_mm: f32::INFINITY,
            ..CrosstalkRequest::default()
        }),
        "distanceMm",
    );
    refused(
        Request::Edge(EdgeRequest {
            kinds: Some(vec![]),
            ..EdgeRequest::default()
        }),
        "kinds",
    );
    refused(
        Request::Courtyards(CourtyardRequest {
            components: Some(vec![]),
            ..CourtyardRequest::default()
        }),
        "components",
    );
    refused(
        Request::Compare(CompareRequest {
            b: MaskSpec {
                nets: Some(BTreeSet::new()),
                ..MaskSpec::default()
            },
            ..CompareRequest::default()
        }),
        "b.nets",
    );
}

/// PV-RAST-1.3: the picture shares the pixel budget with the retained copper maps.
#[test]
fn courtyard_and_keepout_planes_are_bounded_before_drawing() {
    use crate::raster::FLATTENED;
    let mut board = busy_board();
    let before = FLATTENED.get();
    // Four layers or four forbidden kinds fill the budget. The last case exceeds
    // it with maps alone, as the keep-out then applies to every layer.
    for (layers, layer, no_images) in [(4, Layer::TOP_COPPER, false), (6, Layer::KeepOut, true)] {
        board.copper_layer_count = layers;
        board.zones.last_mut().unwrap().layer = layer;
        let frame = FrameSpec {
            window: Some([0.0, 0.0, 16.0, 16.0]),
            max_width: 4096,
            max_height: 4096,
            ..FrameSpec::default()
        };
        let yards = CourtyardRequest {
            frame: frame.clone(),
            no_images,
            ..CourtyardRequest::default()
        };
        let rules = KeepoutRequest {
            frame,
            no_images,
            ..KeepoutRequest::default()
        };
        assert_eq!(
            courtyards(&board, &yards).unwrap_err().code,
            "image_too_large"
        );
        assert_eq!(
            keepouts(&board, &rules).unwrap_err().code,
            "image_too_large"
        );
    }
    assert_eq!(FLATTENED.get(), before);
}

/// PV-RAST-1.3 and 2.1: a check of a deep board is refused before it draws anything.
#[test]
fn too_many_layer_pairs_are_refused_before_drawing() {
    use crate::raster::FLATTENED;
    let mut board = busy_board();
    board.copper_layer_count = 10;
    let mut request = ReturnPathRequest {
        nets: BTreeSet::from([1]),
        signal_layers: Some(board.copper_layers()),
        ..ReturnPathRequest::default()
    };
    let before = FLATTENED.get();
    let code = |r: &ReturnPathRequest| return_path(&board, r).unwrap_err().code;
    assert_eq!(code(&request), "too_many_images");
    let coupled = crosstalk(&board, &CrosstalkRequest::default());
    assert_eq!(coupled.unwrap_err().code, "too_many_images");
    request.no_images = true;
    request.frame.max_width = 4096;
    request.frame.max_height = 4096;
    assert_eq!(code(&request), "image_too_large");
    assert_eq!(FLATTENED.get(), before);
    request.frame = FrameSpec {
        max_width: 200,
        ..FrameSpec::default()
    };
    // Eighteen neighbours of ten layers, without pictures.
    assert_eq!(return_path(&board, &request).unwrap().pairs.len(), 18);
}

#[cfg(feature = "serde")]
mod json {
    use serde_json::{Value, from_value, json, to_value};

    use super::*;

    /// Checks that `down` is `up` with the Y of every point turned over, and gives how many
    /// points there were. A point is a list of two numbers that are not both whole numbers in
    /// JSON, as the indices of tracks are.
    fn mirrored(up: &Value, down: &Value, at: &str) -> usize {
        let point = |v: &Value| {
            let p = v.as_array().filter(|p| p.len() == 2)?;
            (p[0].is_f64() && p[1].is_f64()).then(|| [p[0].as_f64(), p[1].as_f64()])
        };
        let corners = |v: &Value| {
            let c = v.as_array().filter(|c| c.len() == 2)?;
            Some([point(&c[0])?, point(&c[1])?])
        };
        if at.ends_with("ounds")
            && let (Some([a, b]), Some([c, d])) = (corners(up), corners(down))
        {
            assert_eq!([a[0], b[0]], [c[0], d[0]], "{at}");
            assert_eq!([a[1], b[1]], [d[1], c[1]].map(|y| y.map(|y| -y)), "{at}");
            assert!(c[1] <= d[1], "{at}");
            return 2;
        }
        if let (Some(a), Some(b)) = (point(up), point(down)) {
            assert_eq!([a[0], a[1]], [b[0], b[1].map(|y| -y)], "{at}");
            return 1;
        }
        match (up, down) {
            (Value::Array(a), Value::Array(b)) => {
                assert_eq!(a.len(), b.len(), "{at}");
                a.iter().zip(b).map(|(a, b)| mirrored(a, b, at)).sum()
            }
            (Value::Object(a), Value::Object(b)) => {
                assert_eq!(a.len(), b.len(), "{at}");
                a.iter()
                    .map(|(k, v)| mirrored(v, &b[k], &format!("{at}.{k}")))
                    .sum()
            }
            _ => {
                assert_eq!(up, down, "{at}");
                0
            }
        }
    }

    /// PV-RAST-3.11: with Y down, every point of every report has its Y turned over, boxes
    /// stay ordered, and nothing else changes.
    #[test]
    fn reports_speak_the_axes_of_the_request() {
        let board = busy_board();
        let on = BoardRenderer::new(&board);
        let up = FrameSpec {
            window: Some([1.0, 3.0, 38.0, 14.0]),
            ..FrameSpec::default()
        };
        let down = FrameSpec {
            window: Some([1.0, -17.0, 38.0, 14.0]),
            y_down: true,
            ..up
        };
        let points = [8, 3, 2, 1, 1, 2];
        for ((a, b), least) in requests(&up).iter().zip(&requests(&down)).zip(points) {
            let (a, b) = (on.check(a).unwrap(), on.check(b).unwrap());
            assert_eq!(a.images, b.images);
            let [mut a, mut b] = [&a, &b].map(|o| to_value(&o.report).unwrap());
            let frames = [&mut a, &mut b].map(|v| v.as_object_mut().unwrap().remove("frame"));
            let [Some(up), Some(down)] = frames else {
                unreachable!("every report has its frame")
            };
            assert_eq!(
                (&up["yDown"], &down["yDown"]),
                (&json!(false), &json!(true))
            );
            let corners = |v: &Value| json!({"bounds": [v["min"], v["max"]]});
            assert_eq!(mirrored(&corners(&up), &corners(&down), ""), 2);
            assert_eq!(down["min"], json!([1.0, -17.0]));
            let found = mirrored(&a, &b, "");
            assert!(found >= least, "{found} points in {a}");
        }
    }

    /// PV-RAST-5.2: a check is named by its operation, layers by their key, and a field the
    /// check does not have is an error that names it.
    #[test]
    fn requests_are_read_strictly_by_operation() {
        let read = |v: Value| from_value::<Request>(v);
        let request = read(json!({
            "operation": "returnPath", "nets": [1], "layers": ["top_copper"],
            "searchMm": 2, "frame": {"yDown": true},
        }))
        .unwrap();
        let Request::ReturnPath(r) = &request else {
            panic!("{request:?}")
        };
        assert_eq!(r.signal_layers, Some(vec![Layer::TOP_COPPER]));
        assert_eq!((r.search_mm, r.frame.y_down), (Some(2.0), true));
        assert_eq!(read(to_value(&request).unwrap()).unwrap(), request);
        for (wrong, field) in [
            (
                json!({"operation": "returnPath", "kinds": ["via"]}),
                "kinds",
            ),
            (json!({"operation": "keepouts", "nets": [1]}), "nets"),
            (
                json!({"operation": "compare", "a": {"side": "top"}}),
                "side",
            ),
            (
                json!({"operation": "edge", "frame": {"noImages": true}}),
                "noImages",
            ),
            (json!({"operation": "erc"}), "erc"),
            (json!({"operation": "edge", "kinds": ["wire"]}), "wire"),
        ] {
            let e = read(wrong).unwrap_err().to_string();
            assert!(e.contains(field), "{field}: {e}");
        }
        let capture = json!({"images": [{"net": [1]}]});
        let e = from_value::<crate::CaptureRequest>(capture).unwrap_err();
        assert!(e.to_string().contains("`net`"), "{e}");
        // The names a schema lists are those that are read.
        for (request, name) in requests(&FrameSpec::default())
            .iter()
            .zip(Request::OPERATIONS)
        {
            assert_eq!(to_value(request).unwrap()["operation"], name);
        }
        let report = BoardRenderer::new(&busy_board())
            .check(&requests(&FrameSpec::default())[1])
            .unwrap()
            .report;
        let v = to_value(report).unwrap();
        assert_eq!(v["operation"], "crosstalk");
        assert_eq!(v["pairs"][0]["layerA"], "top_copper");
    }
}
