//! What the SVG documents must hold whatever draws them.

use ecad_model::Board;
use ecad_model::board::{BoardText, Component, Pad, PadShape, TextRole, Track, Via, ViaProtection};
use ecad_model::geometry::{
    Contour, HAlign, Point, Shape, Size, Text, TextMetrics, TextStyle, VAlign, mm,
};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::schematic::{Pin, SchSymbol, Sheet, Wire};
use ecad_svg::{BoardOptions, PcbOptions, View, render_board, render_sheet};

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

fn text(s: &str, at: Point) -> Text {
    Text {
        text: s.into(),
        position: at,
        rotation: 0.0,
        style: TextStyle {
            height: mm(1.0),
            h_align: HAlign::Center,
            v_align: VAlign::Middle,
            ..TextStyle::default()
        },
        visible: true,
    }
}

fn board() -> Board {
    let mut b = Board::default();
    b.outlines.push(Contour::rect(p(0.0, 0.0), p(20.0, 10.0)));
    b.copper_layer_count = 2;
    let gnd = b.intern_net("GND");
    b.components.push(Component {
        designator: "R1".into(),
        position: p(5.0, 5.0),
        side: Side::Top,
        ..Component::default()
    });
    b.pads.push(Pad {
        component: Some(0),
        number: "1".into(),
        position: p(5.0, 5.0),
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        mask: [true, false],
        net: Some(gnd),
        ..Pad::default()
    });
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.25),
        shape: Shape::Line {
            start: p(5.0, 5.0),
            end: p(15.0, 5.0),
        },
        net: Some(gnd),
        component: None,
        id: None,
    });
    b.vias.push(Via {
        position: p(15.0, 5.0),
        diameter: mm(0.6),
        drill: mm(0.3),
        span: LayerSpan::THROUGH,
        net: Some(gnd),
        mask: [ecad_model::board::ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
    b.texts.push(BoardText {
        layer: Layer::Silkscreen(Side::Top),
        text: text("R1", p(5.0, 7.0)),
        role: TextRole::Designator,
        component: Some(0),
        knockout: false,
        frame: None,
        id: None,
    });
    b
}

fn balanced(svg: &str) {
    assert!(
        svg.starts_with("<svg") && svg.ends_with("</svg>"),
        "a whole document"
    );
    assert_eq!(
        svg.matches("<g").count(),
        svg.matches("</g>").count(),
        "groups close"
    );
    assert_eq!(svg.matches("<svg").count(), 1);
}

fn layer_groups(svg: &str) -> Vec<String> {
    svg.match_indices("data-layer=\"")
        .map(|(i, m)| {
            let rest = &svg[i + m.len()..];
            rest[..rest.find('"').unwrap()].to_owned()
        })
        .collect()
}

#[test]
fn a_board_shows_copper_silkscreen_and_holes_by_default() {
    let svg = render_board(&board(), &PcbOptions::default());
    balanced(&svg);
    assert!(svg.contains("viewBox=\""));
    let groups = layer_groups(&svg);
    for want in [
        Layer::TOP_COPPER.key(),
        Layer::BOTTOM_COPPER.key(),
        "holes".into(),
    ] {
        assert!(groups.contains(&want), "{want} in {groups:?}");
    }
    assert!(
        groups.contains(&Layer::Silkscreen(Side::Top).key()),
        "{groups:?}"
    );
    assert!(
        !groups.contains(&Layer::SolderMask(Side::Top).key()),
        "{groups:?}"
    );
    assert!(
        svg.contains("R1"),
        "the designator is findable in the document"
    );
}

#[test]
fn a_board_shows_only_the_asked_layers_and_holes_on_request() {
    let svg = render_board(
        &board(),
        &PcbOptions {
            layers: Some(vec![Layer::TOP_COPPER]),
            holes: false,
            ..PcbOptions::default()
        },
    );
    balanced(&svg);
    assert_eq!(layer_groups(&svg), vec![Layer::TOP_COPPER.key()]);
}

#[test]
fn an_empty_contour_cannot_break_the_following_svg_path() {
    use ecad_draw::board::board_drawing;
    use ecad_draw::{Item, Prim};
    let mut drawing = board_drawing(&board(), &BoardOptions::default());
    drawing.layers[0].items = vec![Item::new(Prim::Fill {
        rings: vec![vec![], vec![[1.0, 1.0], [2.0, 1.0], [1.0, 2.0]]],
    })];
    let svg = ecad_svg::render_drawing(&drawing, &|_| true);
    assert!(svg.contains(r#"d="M1 -1L2 -1L1 -2Z""#));
}

#[test]
fn the_bottom_view_is_mirrored() {
    let top = render_board(&board(), &PcbOptions::default());
    let bottom = render_board(
        &board(),
        &PcbOptions {
            board: BoardOptions {
                side: View::Bottom,
                ..BoardOptions::default()
            },
            ..PcbOptions::default()
        },
    );
    balanced(&bottom);
    assert_ne!(top, bottom);
}

#[test]
fn a_sheet_fills_its_paper_and_keeps_its_text_findable() {
    let mut s = Sheet {
        name: "root".into(),
        file_name: "demo.kicad_sch".into(),
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Sheet::default()
    };
    s.symbols.push(SchSymbol {
        designator: "U7".into(),
        pins: vec![Pin {
            number: "3".into(),
            name: "CLK".into(),
            position: p(50.0, 50.0),
            length: mm(2.54),
            show_number: true,
            show_name: true,
            number_size: mm(1.27),
            name_size: mm(1.27),
            ..Pin::default()
        }],
        ..SchSymbol::default()
    });
    s.wires.push(Wire {
        points: vec![p(50.0, 50.0), p(40.0, 50.0)],
        ..Wire::default()
    });
    s.texts.push(text("Power & <sense>", p(60.0, 60.0)));
    let svg = render_sheet(&s, &ecad_svg::SheetTheme::default());
    balanced(&svg);
    assert!(
        svg.contains(r#"width="297mm" height="210mm""#),
        "{}",
        &svg[..200]
    );
    assert!(svg.contains("CLK"));
    assert!(svg.contains("Power &amp; &lt;sense&gt;"), "text is escaped");
}

#[test]
fn opacity_is_applied_to_the_layer_group_only() {
    let mut b = board();
    let mut track = b.tracks[0].clone();
    track.layer = Layer::BOTTOM_COPPER;
    b.tracks.extend([track.clone(), track]);
    let svg = render_board(&b, &PcbOptions::default());
    let group = svg
        .split_once("data-layer=\"bottom_copper\"")
        .unwrap()
        .1
        .split_once("</g>")
        .unwrap()
        .0;
    assert!(group.starts_with(" opacity=\"0.6667\""));
    assert!(!group.contains("stroke-opacity") && !group.contains("fill-opacity"));
    assert!(group.matches("stroke-width").count() >= 2);
}

/// V7-8: what every stroke of a layer shares is written once, on its group, and everything
/// filled still names its fill.
#[test]
fn strokes_inherit_their_style_from_the_layer_group() {
    let svg = render_board(&board(), &PcbOptions::default());
    let groups = svg.matches("<g data-layer=").count();
    assert_eq!(svg.matches("stroke-linecap=\"round\"").count(), groups);
    assert_eq!(svg.matches("fill=\"none\"").count(), groups);
    for tag in svg.split('<').filter(|t| {
        ["path ", "circle ", "rect ", "text "]
            .iter()
            .any(|name| t.starts_with(name))
    }) {
        assert!(
            tag.contains(" stroke=\"#") != tag.contains(" fill=\"#"),
            "{tag}"
        );
    }
}

/// DR13, CONTRACT D7: a clear item masks only the earlier items of its own layer and is
/// never painted in the page colour.
fn mask_ids(svg: &str) -> Vec<String> {
    svg.split("<mask id=\"")
        .skip(1)
        .map(|s| s[..s.find('"').unwrap()].to_owned())
        .collect()
}

fn square(x: f64, y: f64, s: f64, clear: bool) -> ecad_model::board::Graphic {
    ecad_model::board::Graphic {
        layer: Layer::TOP_COPPER,
        shape: Shape::Rect {
            min: p(x, y),
            max: p(x + s, y + s),
            corner_radius: 0,
        },
        stroke: ecad_model::geometry::Stroke::default(),
        filled: true,
        component: None,
        net: None,
        clear,
        keepout: None,
        id: None,
    }
}

#[test]
fn clear_items_mask_earlier_items_instead_of_painting_the_page_colour() {
    let mut b = board();
    b.graphics.push(square(1.0, 1.0, 8.0, false));
    b.graphics.push(square(2.0, 2.0, 6.0, true));
    b.graphics.push(square(4.0, 4.0, 2.0, false));
    let svg = render_board(&b, &PcbOptions::default());
    balanced(&svg);
    // The page colour fills the page rectangle only.
    assert_eq!(svg.matches("#001023").count(), 1, "{svg}");
    let id = mask_ids(&svg).pop().expect("a mask for the clear run");
    let mask = svg.find(&format!("<mask id=\"{id}\"")).unwrap();
    let masked = svg.find(&format!("<g mask=\"url(#{id})\">")).unwrap();
    assert!(mask < masked);
    // The later 2 mm square is drawn after (outside) the masked group.
    let group_end = masked + svg[masked..].find("</g>").unwrap() + 4;
    let rest = &svg[group_end..];
    assert!(
        rest[..rest.find("</g>").unwrap()].contains("<path"),
        "{svg}"
    );
}

/// DR20: Altium's backslash overbars apply to net identifiers only.
#[test]
fn backslash_overbars_only_on_net_identifiers() {
    use ecad_model::schematic::{LabelKind, LabelShape, NetLabel};
    use ecad_svg::SheetTheme;
    let mut note = text("C:\\x\\y", p(10.0, 10.0));
    note.style.font = Some("Arial".into());
    let mut name = text("R\\S\\T", p(10.0, 30.0));
    name.style.font = Some("Arial".into());
    // As the text of an Altium file says it is: a backslash in a KiCad name is a character.
    note.style.metrics = TextMetrics::Altium;
    name.style.metrics = TextMetrics::Altium;
    let sheet = Sheet {
        texts: vec![note],
        labels: vec![NetLabel {
            kind: LabelKind::Local,
            shape: LabelShape::None,
            text: name,
            graphics: Vec::new(),
            length: None,
            parameters: std::collections::BTreeMap::new(),
        }],
        ..Sheet::default()
    };
    let svg = render_sheet(&sheet, &SheetTheme::altium());
    assert!(svg.contains("C:\\x\\y"), "{svg}");
    assert_eq!(
        svg.matches("text-decoration=\"overline\"").count(),
        1,
        "{svg}"
    );
    assert!(
        svg.contains(r#"<tspan text-decoration="overline">RS</tspan>T"#),
        "{svg}"
    );
}

/// KS7, R7: the SVG writes a text box's text wrapped, line by line, as the canvas draws it
/// (both take the lines from the drawing).
#[test]
fn text_box_text_is_written_wrapped() {
    use ecad_model::geometry::{Fill, Stroke, TextMetrics};
    use ecad_model::schematic::{BoxMargins, SchTextBox};
    let mut t = text("alpha beta gamma delta epsilon", p(11.0, 19.0));
    t.style.metrics = TextMetrics::Altium;
    t.style.font = Some("Arial".into());
    t.style.h_align = HAlign::Left;
    t.style.v_align = VAlign::Top;
    let sheet = Sheet {
        text_boxes: vec![SchTextBox {
            min: p(10.0, 10.0),
            max: p(22.0, 20.0),
            margins: BoxMargins::uniform(mm(1.0)),
            text: t,
            stroke: Stroke::default(),
            fill: Fill::None,
        }],
        ..Sheet::default()
    };
    let svg = render_sheet(&sheet, &ecad_svg::SheetTheme::altium());
    let start = svg.find("<text").unwrap();
    let end = start + svg[start..].find("</text>").unwrap();
    let lines = svg[start..end].matches("<tspan x=\"0\"").count();
    assert!(lines >= 2, "{}", &svg[start..end]);
    assert!(svg[start..end].contains(">alpha "), "{}", &svg[start..end]);
}

/// KS20, AS17: a sheet instance is written with that instance's unit and designator, and
/// a field that shows its name is written `name: value`.
#[test]
fn sheet_instances_are_written_with_their_own_unit_and_shown_field_names() {
    use ecad_model::schematic::{Field, FieldRole, UnitBody};
    let field = |name: &str, value: &str, role, show_name| Field {
        name: name.into(),
        text: text(value, p(10.0, 10.0)),
        role,
        show_name,
    };
    let pin = |name: &str| Pin {
        number: "1".into(),
        name: name.into(),
        position: p(50.0, 50.0),
        length: mm(2.54),
        show_name: true,
        name_size: mm(1.27),
        ..Pin::default()
    };
    let mut s = Sheet::default();
    s.symbols.push(SchSymbol {
        designator: "U1".into(),
        unit: 1,
        unit_count: 2,
        pins: vec![pin("INA")],
        fields: vec![
            field("Reference", "U1", FieldRole::Reference, false),
            field("Rating", "50V", FieldRole::Other, true),
        ],
        instance_units: [("/b".to_owned(), 2)].into(),
        instance_designators: [("/b".to_owned(), "U9".to_owned())].into(),
        other_units: vec![UnitBody {
            unit: 2,
            graphics: Vec::new(),
            pins: vec![pin("INB")],
        }],
        ..SchSymbol::default()
    });
    let theme = ecad_svg::SheetTheme::default();
    let stored = render_sheet(&s, &theme);
    assert!(stored.contains("U1A") && stored.contains("INA"), "{stored}");
    assert!(stored.contains("Rating: 50V"), "{stored}");
    let b = ecad_svg::render_sheet_in(&s, "/b", &theme);
    balanced(&b);
    assert!(b.contains("U9B") && b.contains("INB"), "{b}");
    assert!(!b.contains("U1A") && !b.contains("INA"), "{b}");
    assert_eq!(ecad_svg::render_sheet_in(&s, "/a", &theme), stored);
}

/// DR-7: characters XML forbids (here from NUL-padded source strings) are left out, so
/// the document still parses.
#[test]
fn control_characters_are_left_out_of_the_document() {
    let mut s = Sheet::default();
    for font in [None, Some("Times New Roman".to_owned())] {
        let mut t = text("A\u{1}B\u{0}\u{FFFF}", p(10.0, 10.0));
        t.style.font = font;
        s.texts.push(t);
    }
    let svg = render_sheet(&s, &ecad_svg::SheetTheme::kicad());
    balanced(&svg);
    let bad: Vec<char> = svg
        .chars()
        .filter(|&c| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || c == '\u{FFFF}')
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
    assert!(svg.contains(">AB<"), "{svg}");
}

/// DR-8: two previews inlined in one HTML page do not share mask ids, and each document
/// refers to its own masks.
#[test]
fn mask_ids_differ_between_documents() {
    let svgs: Vec<String> = [2.0, 3.0]
        .into_iter()
        .map(|x| {
            let mut b = board();
            b.graphics.push(square(1.0, 1.0, 8.0, false));
            b.graphics.push(square(x, 2.0, 4.0, true));
            // Drawn over the first run, so the second run needs a mask of its own (D4-11).
            b.graphics.push(square(1.0, 4.0, 4.0, false));
            b.graphics.push(square(2.0, 5.0, 1.0, true));
            render_board(&b, &PcbOptions::default())
        })
        .collect();
    let ids: Vec<Vec<String>> = svgs.iter().map(|s| mask_ids(s)).collect();
    for (svg, ids) in svgs.iter().zip(&ids) {
        assert_eq!(ids.len(), 2, "{svg}");
        assert_ne!(ids[0], ids[1]);
        for id in ids {
            assert!(svg.contains(&format!("url(#{id})")), "{svg}");
        }
    }
    assert!(ids[0].iter().all(|id| !ids[1].contains(id)), "{ids:?}");
}

/// D4-11: separate clear runs (knockouts) share masks: the document stays shallow, and an
/// item drawn over an earlier run still closes it first.
#[test]
fn separate_clear_runs_do_not_nest_the_layer() {
    let mut b = board();
    for i in 0..1000u32 {
        let (x, y) = (f64::from(i % 40) * 3.0, 20.0 + f64::from(i / 40) * 3.0);
        b.graphics.push(square(x, y, 2.0, false));
        b.graphics.push(square(x + 0.5, y + 0.5, 1.0, true));
    }
    let svg = render_board(&b, &PcbOptions::default());
    balanced(&svg);
    let mut depth = 0usize;
    let mut deepest = 0;
    for tag in svg.split('<').skip(1) {
        if tag.starts_with("/g>") {
            depth -= 1;
        } else if tag.starts_with("g ") || tag.starts_with("g>") {
            depth += 1;
            deepest = deepest.max(depth);
        }
    }
    assert!(deepest < 10, "nesting {deepest}");
    let ids = mask_ids(&svg);
    assert!(!ids.is_empty(), "{ids:?}");
}

/// D4-12: spaces in outline-font text are kept.
#[test]
fn outline_text_keeps_its_spaces() {
    use ecad_svg::SheetTheme;
    let mut note = text("A   B  ", p(10.0, 10.0));
    note.style.font = Some("Arial".into());
    let sheet = Sheet {
        texts: vec![note],
        ..Sheet::default()
    };
    let svg = render_sheet(&sheet, &SheetTheme::altium());
    let at = svg.find("A   B  ").expect("the text");
    let open = svg[..at].rfind("<text").unwrap();
    assert!(svg[open..at].contains(r#"xml:space="preserve""#), "{svg}");
}

#[test]
fn repeated_sheet_pictures_keep_their_data_and_individual_transforms() {
    use ecad_model::schematic::SchImage;
    let image = SchImage {
        min: p(1.0, 2.0),
        max: p(9.0, 6.0),
        mime: "image/png".into(),
        data: vec![0x89, b'P', b'N', b'G'],
        ..SchImage::default()
    };
    let sheet = Sheet {
        images: vec![
            image.clone(),
            SchImage {
                rotation: 30.0,
                opacity: 0.5,
                ..image
            },
        ],
        ..Sheet::default()
    };
    let mut drawing = ecad_draw::sheet::sheet_drawing(&sheet, &ecad_svg::SheetTheme::default());
    for (mirrored, transform) in [(false, "rotate(-30 5 -4)"), (true, "rotate(30 -5 -4)")] {
        drawing.mirrored = mirrored;
        let svg = ecad_svg::render_drawing(&drawing, &|_| true);
        let pictures: Vec<_> = svg
            .split("<image ")
            .skip(1)
            .map(|image| image.split_once("/>").unwrap().0)
            .collect();
        assert_eq!(pictures.len(), 2);
        for &pic in &pictures {
            assert!(
                pic.contains(r#"href="data:image/png;base64,iVBORw==" preserveAspectRatio="none""#),
                "{pic}"
            );
        }
        assert!(!pictures[0].contains("transform="));
        assert!(pictures[1].contains(transform), "{}", pictures[1]);
        assert!(pictures[1].contains(r#"opacity="0.5""#));
    }
}

/// D6-2: KiCad TrueType text is written from its first baseline, where KiCad puts it for
/// each vertical alignment, not aligned by its em box.
#[test]
fn svg_outline_text_is_drawn_from_its_baseline() {
    // 2 mm text: an em of 2.8 mm, lines 3.36 mm apart, a block of 1.17 × 2 + 3.36 mm.
    for (v, first) in [
        (VAlign::Top, ["2", "5.36"]),
        (VAlign::Middle, ["-0.85", "2.51"]),
        (VAlign::Bottom, ["-3.7", "-0.34"]),
    ] {
        let mut t = text("A\nB", p(60.0, 60.0));
        t.style.font = Some("Arial".into());
        t.style.height = mm(2.0);
        t.style.v_align = v;
        let s = Sheet {
            paper: Some(Size::new(mm(297.0), mm(210.0))),
            texts: vec![t],
            ..Sheet::default()
        };
        let svg = render_sheet(&s, &ecad_svg::SheetTheme::default());
        let start = svg.find("<text ").expect("outline text");
        let element = &svg[start..svg[start..].find("</text>").unwrap() + start];
        assert!(
            element.contains(r#"dominant-baseline="alphabetic""#),
            "{element}"
        );
        for y in first {
            assert!(
                element.contains(&format!(r#"<tspan x="0" y="{y}">"#)),
                "{v:?}: {element}"
            );
        }
    }
}

/// PV-CONV-5.3: mirrored outline text is written turned over about its anchor, as is outline
/// text in a mirrored view; mirrored text in a mirrored view reads normally.
#[test]
fn reflected_outline_text_is_turned_over_about_its_anchor() {
    let mut t = text("Label", p(5.0, 4.0));
    t.style.font = Some("Arial".into());
    t.style.h_align = HAlign::Left;
    t.rotation = 30.0;
    for (text_mirrored, view, transform) in [
        (false, View::Top, "translate(5 -4) rotate(-30)"),
        (true, View::Top, "translate(5 -4) rotate(-30) scale(-1 1)"),
        (
            false,
            View::Bottom,
            "translate(-5 -4) rotate(30) scale(-1 1)",
        ),
        (true, View::Bottom, "translate(-5 -4) rotate(30)"),
    ] {
        t.style.mirrored = text_mirrored;
        let mut b = board();
        b.texts = vec![BoardText {
            layer: Layer::Silkscreen(if matches!(view, View::Top) {
                Side::Top
            } else {
                Side::Bottom
            }),
            text: t.clone(),
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        }];
        let svg = render_board(
            &b,
            &PcbOptions {
                board: BoardOptions {
                    side: view,
                    ..BoardOptions::default()
                },
                ..PcbOptions::default()
            },
        );
        let start = svg.split_once("<text ").unwrap().1;
        let tag = start.split_once('>').unwrap().0;
        assert!(
            tag.contains(&format!(r#"transform="{transform}""#)),
            "{tag}"
        );
        assert!(tag.contains(r#"text-anchor="start""#), "{tag}");
    }
}
