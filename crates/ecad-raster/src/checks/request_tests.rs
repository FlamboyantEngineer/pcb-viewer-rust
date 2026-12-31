//! All checks on one board that has something for each to find.

use std::collections::BTreeSet;

use ecad_model::board::{Component, Graphic, KeepOut, Net, Track, Via, Zone};
use ecad_model::geometry::{Contour, Point, Shape, Stroke, mm};
use ecad_model::{Board, Layer, Side};

use crate::checks::*;
use crate::raster::tests::slot_board;
use crate::{BoardRenderer, ErrorCode, FrameSpec, Image, Limits};

/// [`slot_board`] with a part over the trace, a keep-out on it, a trace of another net under it
/// and a layer change with a return via.
fn busy_board() -> Board {
    let mut b = slot_board();
    b.nets.push(Net::new("OTHER"));
    let line = |x0, y0, x1, y1| Shape::Line {
        start: Point::from_mm(x0, y0),
        end: Point::from_mm(x1, y1),
    };
    let track = |shape, net| Track {
        net: Some(net),
        ..Track::new(Layer::BOTTOM_COPPER, mm(0.4), shape)
    };
    b.tracks.push(track(line(12.0, 8.0, 12.0, 12.0), 2));
    b.tracks.push(track(line(35.0, 10.0, 35.0, 13.0), 1));
    let via = |x, y, net| Via {
        net: Some(net),
        ..Via::new(Point::from_mm(x, y), mm(0.6), mm(0.3))
    };
    b.vias.extend([via(35.0, 10.0, 1), via(37.0, 11.0, 0)]);
    b.components.push(Component {
        designator: "L1".into(),
        ..Component::default()
    });
    let yard = |a: [f64; 2], c: [f64; 2]| Graphic {
        component: Some(0),
        ..Graphic::new(
            Layer::Courtyard(Side::Top),
            line(a[0], a[1], c[0], c[1]),
            Stroke {
                width: mm(0.1),
                ..Stroke::default()
            },
        )
    };
    let corners = [[24.0, 8.0], [28.0, 8.0], [28.0, 11.0], [24.0, 11.0]];
    for i in 0..4 {
        b.graphics.push(yard(corners[i], corners[(i + 1) % 4]));
    }
    b.zones.push(Zone {
        keepout: Some(KeepOut::ALL),
        ..Zone::new(
            Layer::TOP_COPPER,
            Contour::rect(Point::from_mm(30.0, 9.0), Point::from_mm(32.0, 12.0)),
        )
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

/// PV-RAST-3.10: every colour of a legend is in the picture of a board that has the case, also
/// with the colours of the host.
#[test]
fn legends_have_the_colours_of_the_pictures() {
    let mut board = busy_board();
    // The trace over a hole of the plane, and copper up to the edge of the board.
    board.zones[0].fill[0].holes.push(Contour::rect(
        Point::from_mm(8.0, 9.0),
        Point::from_mm(9.0, 11.0),
    ));
    let mut to_the_edge = board.tracks[0].clone();
    to_the_edge.net = Some(0);
    to_the_edge.shape = Shape::Line {
        start: Point::from_mm(38.0, 18.0),
        end: Point::from_mm(40.0, 18.0),
    };
    board.tracks.push(to_the_edge);
    // Every colour another, on a light ground.
    let light = CheckColors {
        background: [250, 250, 250],
        outside: [240, 240, 255],
        board: [220, 235, 220],
        plane: [180, 180, 190],
        other_copper: [200, 200, 205],
        own_copper: [120, 120, 130],
        uncovered: [150, 0, 150],
        split: [10, 10, 10],
        void: [120, 90, 0],
        stitch: [0, 100, 130],
        first: [170, 20, 20],
        second: [20, 60, 170],
        both: [30, 0, 60],
        first_other: [240, 180, 180],
        second_other: [180, 190, 240],
        hit: [200, 0, 0],
        outline: [130, 110, 0],
        keepout: [245, 240, 200],
    };
    let mut requests = requests(&FrameSpec::default()).to_vec();
    requests.push(Request::Crosstalk(CrosstalkRequest {
        nets: Some(BTreeSet::from([0, 2])),
        ..CrosstalkRequest::default()
    }));
    for colors in [CheckColors::default(), light] {
        let on = BoardRenderer::new(&board).with_colors(colors);
        for request in &requests {
            let out = on.check(request).unwrap();
            assert_eq!(out.images.len(), 1, "{request:?}");
            assert!(out.legend.len() >= 3, "{:?}", out.legend);
            for entry in &out.legend {
                // The trace of this board has a margin on both sides wherever there is plane.
                if entry.meaning != Meaning::NoMargin {
                    assert!(close_to(&out.images[0], entry.color) > 0, "{entry}");
                }
            }
        }
    }
    let out = BoardRenderer::new(&board).check(&requests[5]).unwrap();
    let text: Vec<String> = out.legend.iter().map(ToString::to_string).collect();
    assert_eq!(text, ["only A #c83c3c", "only B #3c6edc", "both #ffffff"]);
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

/// PV-RAST-8.2: a report on white paper with one net in full colour, beside a renderer for the screen that
/// was given the same shapes.
#[test]
fn a_picture_has_the_colours_of_the_host_and_the_chosen_net() {
    use crate::{CaptureRequest, FlatBoard, ImageSpec};
    use ecad_draw::Rgba;
    use ecad_draw::board::{BoardColors, BoardOptions};
    let board = busy_board();
    let white = BoardOptions {
        colors: BoardColors {
            background: Rgba([255; 4]),
            ..BoardColors::kicad()
        },
        ..BoardOptions::default()
    };
    let from = |side, nets: &[usize]| ImageSpec {
        side,
        layers: Some(vec![Layer::TOP_COPPER]),
        nets: nets.iter().copied().collect(),
        ..ImageSpec::default()
    };
    let request = CaptureRequest {
        images: vec![
            from(Side::Top, &[]),
            from(Side::Top, &[1]),
            from(Side::Bottom, &[1]),
        ],
        ..CaptureRequest::default()
    };
    let flat = FlatBoard::default();
    let paper = BoardRenderer::with_shapes(&board, flat.clone()).with_options(white);
    let screen = BoardRenderer::with_shapes(&board, flat);
    let printed = paper.capture(&request).unwrap();
    let shown = screen.capture(&request).unwrap();
    assert_eq!(shown, crate::capture(&board, &request).unwrap());
    // The edge of the board is a line. Beside it is the background.
    for image in &printed.images {
        assert_eq!(image.pixel(0, 0), [255; 4]);
    }
    let frame = &printed.frame;
    let one = BTreeSet::from([1]);
    let net = crate::layer_mask(&board, frame, Layer::TOP_COPPER, Some(&one), None);
    let whole: Vec<usize> = (0..net.bits.len()).filter(|i| net.bits[*i]).collect();
    let color = |image: &crate::Image, i: usize| image.rgba[4 * i..4 * i + 4].to_vec();
    let [plain, lit, _] = &printed.images[..] else {
        unreachable!("three images were asked for")
    };
    let full = whole
        .iter()
        .filter(|i| color(lit, **i) == color(plain, **i));
    assert!(full.count() * 10 > whole.len() * 9 && !whole.is_empty());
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
        assert_eq!(e.code, ErrorCode::InvalidRequest, "{field}: {e}");
        assert_eq!(e.field.as_deref(), Some(field), "{e}");
        let name = field.rsplit('.').next().unwrap();
        let camel = name.contains(char::is_uppercase);
        assert!(!camel || !e.message.contains(name), "{e}");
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
    refused(path(&|r| r.frame.margin_mm = -1.0), "frame.marginMm");
    refused(path(&|r| r.frame.max_height = 0), "frame.maxHeight");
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

/// PV-RAST-1.8: a host can ask for measurements alone, even for single-picture reports.
#[test]
fn a_zero_image_limit_allows_only_reports_without_pictures() {
    use crate::raster::FLATTENED;
    let board = busy_board();
    let on = BoardRenderer::new(&board).with_limits(Limits {
        images: Some(0),
        ..Limits::default()
    });
    let checks = requests(&FrameSpec {
        max_width: 200,
        ..FrameSpec::default()
    });
    let before = FLATTENED.get();
    for request in &checks {
        assert_eq!(
            on.check(request).unwrap_err().code,
            ErrorCode::TooManyImages
        );
    }
    assert_eq!(FLATTENED.get(), before);
    for mut request in checks {
        match &mut request {
            Request::ReturnPath(r) => r.no_images = true,
            Request::Crosstalk(r) => r.no_images = true,
            Request::Edge(r) => r.no_images = true,
            Request::Courtyards(r) => r.no_images = true,
            Request::Keepouts(r) => r.no_images = true,
            Request::Compare(r) => r.no_images = true,
        }
        assert_eq!(on.check(&request).unwrap().images, []);
    }
}

/// PV-RAST-1.8: the edge map is reused across layers, while comparison retains both masks.
#[test]
fn edge_and_compare_charge_the_maps_and_the_report_picture() {
    use crate::raster::FLATTENED;
    let board = busy_board();
    let checks = requests(&FrameSpec {
        window: Some([0.0, 0.0, 10.0, 10.0]),
        max_width: 100,
        max_height: 100,
        ..FrameSpec::default()
    });
    for (request, planes) in [(&checks[2], 2), (&checks[5], 3)] {
        let run = |total_pixels| {
            BoardRenderer::new(&board)
                .with_limits(Limits {
                    total_pixels,
                    ..Limits::default()
                })
                .check(request)
        };
        let before = FLATTENED.get();
        let pixels = planes * 10_000;
        assert_eq!(run(pixels - 1).unwrap_err().code, ErrorCode::ImageTooLarge);
        assert_eq!(FLATTENED.get(), before);
        assert_eq!(run(pixels).unwrap().images.len(), 1);
    }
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

/// PV-RAST-1.3 and 1.8: a check of a deep board has a picture for each pair of layers. What is
/// over the limits is refused before anything is drawn.
#[test]
fn too_many_layer_pairs_are_refused_before_drawing() {
    use crate::raster::FLATTENED;
    let mut board = busy_board();
    board.copper_layer_count = 8;
    let small = FrameSpec {
        max_width: 200,
        ..FrameSpec::default()
    };
    let coupled = Request::Crosstalk(CrosstalkRequest {
        frame: small.clone(),
        ..CrosstalkRequest::default()
    });
    let out = BoardRenderer::new(&board).check(&coupled).unwrap();
    assert_eq!(out.images.len(), 7);

    let mut request = ReturnPathRequest {
        frame: small.clone(),
        nets: BTreeSet::from([1]),
        signal_layers: Some(board.copper_layers()),
        ..ReturnPathRequest::default()
    };
    let before = FLATTENED.get();
    let six = BoardRenderer::new(&board).with_limits(Limits {
        images: Some(6),
        ..Limits::default()
    });
    let code = |r: Request| six.check(&r).unwrap_err().code;
    assert_eq!(code(coupled), ErrorCode::TooManyImages);
    assert_eq!(
        code(Request::ReturnPath(request.clone())),
        ErrorCode::TooManyImages
    );
    request.no_images = true;
    request.frame.max_width = 4096;
    request.frame.max_height = 4096;
    assert_eq!(
        return_path(&board, &request).unwrap_err().code,
        ErrorCode::ImageTooLarge
    );
    assert_eq!(FLATTENED.get(), before);
    // Fourteen neighbours of eight layers, without pictures.
    request.frame = small;
    let out = six.check(&Request::ReturnPath(request)).unwrap();
    let Report::ReturnPath(r) = out.report else {
        unreachable!("the report is of the request")
    };
    assert_eq!(r.pairs.len(), 14);
}

/// PV-RAST-3.9: a part the board does not have is no part without a problem.
#[test]
fn an_unknown_part_is_refused() {
    let request = CourtyardRequest {
        components: Some(vec![0, 7]),
        ..CourtyardRequest::default()
    };
    let e = courtyards(&busy_board(), &request).unwrap_err();
    assert_eq!(e.code, ErrorCode::UnknownComponent);
    assert_eq!(e.given.as_deref(), Some("7"));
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

    /// PV-RAST-5.4: names stand for what they name on this board.
    #[test]
    fn requests_are_read_with_names() {
        let mut board = busy_board();
        let info = ecad_model::layer::LayerInfo::new(Layer::BOTTOM_COPPER, "Plane 1");
        board.layers.push(info);
        let same = |named: Value, indexed: Value| {
            let got = Request::from_json(&board, named).unwrap();
            assert_eq!(got, from_value::<Request>(indexed.clone()).unwrap());
            assert_eq!(Request::from_json(&board, indexed).unwrap(), got);
        };
        same(
            json!({"operation": "returnPath", "nets": ["SIG", 2], "layers": ["F.Cu"],
                "referenceNets": ["GND"], "referenceLayers": ["plane 1", "bottom_copper"]}),
            json!({"operation": "returnPath", "nets": [1, 2], "layers": ["top_copper"],
                "referenceNets": [0], "referenceLayers": ["bottom_copper"]}),
        );
        same(
            json!({"operation": "courtyards", "components": ["l1"]}),
            json!({"operation": "courtyards", "components": [0]}),
        );
        same(
            json!({"operation": "compare", "a": {"nets": ["SIG"]}, "b": {"layers": ["Edge.Cuts"]}}),
            json!({"operation": "compare", "a": {"nets": [1]}, "b": {"layers": ["board_outline"]}}),
        );
        let images = json!({"images": [{}, {"nets": ["OTHER"], "layers": ["Plane 1"]}]});
        let capture = crate::CaptureRequest::from_json(&board, images).unwrap();
        assert_eq!(capture.images[1].nets, BTreeSet::from([2]));
        assert_eq!(capture.images[1].layers, Some(vec![Layer::BOTTOM_COPPER]));
    }

    /// PV-RAST-5.4: a name the board does not have is given back with its place.
    #[test]
    fn an_unknown_name_is_refused_with_its_place() {
        let board = busy_board();
        for (request, code, field, given) in [
            (
                json!({"operation": "returnPath", "nets": ["USB"]}),
                ErrorCode::UnknownNet,
                "nets",
                "USB",
            ),
            (
                json!({"operation": "edge", "layers": ["Edge.Cuts"]}),
                ErrorCode::UnknownLayer,
                "layers",
                "Edge.Cuts",
            ),
            (
                json!({"operation": "courtyards", "components": ["U9"]}),
                ErrorCode::UnknownComponent,
                "components",
                "U9",
            ),
            (
                json!({"operation": "compare", "b": {"nets": [""]}}),
                ErrorCode::UnknownNet,
                "b.nets",
                "",
            ),
        ] {
            let e = Request::from_json(&board, request).unwrap_err();
            assert_eq!(e.code, code, "{e}");
            assert_eq!(e.field.as_deref(), Some(field), "{e}");
            assert_eq!(e.given.as_deref(), Some(given), "{e}");
            assert!(e.message.contains(given), "{e}");
        }
        let e = crate::CaptureRequest::from_json(&board, json!({"images": [{}, {"nets": ["X"]}]}));
        assert_eq!(e.unwrap_err().field.as_deref(), Some("images[1].nets"));
        for wrong in [
            json!({"operation": "edge", "nets": "GND"}),
            json!({"operation": "erc"}),
            json!(null),
        ] {
            let e = Request::from_json(&board, wrong).unwrap_err();
            assert_eq!(e.code, ErrorCode::InvalidRequest, "{e}");
        }
    }

    /// PV-RAST-5.5: a report that was stored is read back, without its pictures.
    #[test]
    fn reports_survive_json() {
        let board = busy_board();
        for request in requests(&FrameSpec::default()) {
            let report = BoardRenderer::new(&board).check(&request).unwrap().report;
            let mut stored = to_value(&report).unwrap();
            assert_eq!(from_value::<Report>(stored.clone()).unwrap(), report);
            // One from before the field.
            let fields = stored.as_object_mut().unwrap();
            fields.remove("notChecked");
            assert!(from_value::<Report>(stored).is_ok());
        }
    }

    /// PV-RAST-4.1: a code is the same text in JSON as from `as_str`.
    #[test]
    fn errors_have_a_code_a_place_and_a_message() {
        for text in [
            "invalid_request",
            "no_images",
            "too_many_images",
            "unknown_net",
            "unknown_layer",
            "unknown_component",
            "no_nets",
            "invalid_frame",
            "empty_window",
            "invalid_scale",
            "image_too_large",
            "no_outline",
            "distance_too_large",
            "render_failed",
            "invalid_svg",
        ] {
            let code: ErrorCode = from_value(json!(text)).unwrap();
            assert_eq!(code.as_str(), text);
        }
        let old = json!({"code": "no_nets", "message": "Name one"});
        assert_eq!(from_value::<crate::Error>(old).unwrap().field, None);
        let far = Request::from_json(
            &busy_board(),
            json!({"operation": "crosstalk", "distanceMm": 50}),
        );
        let e = BoardRenderer::new(&busy_board())
            .check(&far.unwrap())
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::DistanceTooLarge);
        assert_eq!(e.field.as_deref(), Some("distanceMm"));
        assert!(!e.message.contains("distanceMm"), "{e}");
    }
}
