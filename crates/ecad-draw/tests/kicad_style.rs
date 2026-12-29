//! What the KiCad drawing style promises, pinned by measured shapes: global labels (PV-DRAW-3.9), wrapped text boxes (PV-FONT-4) and tabs
//! (PV-FONT-1.6). The tests compare outlines as sets of corners, so they do not depend on
//! where an outline starts or which way it runs.

use ecad_draw::font::{StrokeFont, StrokeStyle, layout, line_width};
use ecad_draw::sheet::{SheetTheme, sheet_drawing, sheet_drawing_in};
use ecad_draw::{Anchor, Prim, wrap_words};
use ecad_model::geometry::{HAlign, Point, Size, Text, TextMetrics, TextStyle, VAlign, mm};
use ecad_model::schematic::{LabelKind, LabelShape, NetLabel, Sheet};

fn near(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 2e-4 && (a[1] - b[1]).abs() < 2e-4
}

/// Both lists hold the same points, in any order.
#[track_caller]
fn same_corners(got: &[[f32; 2]], want: &[[f32; 2]]) {
    assert!(
        want.iter().all(|w| got.iter().any(|g| near(*g, *w)))
            && got.iter().all(|g| want.iter().any(|w| near(*g, *w))),
        "got {got:?}, want {want:?}"
    );
}

fn global(shape: LabelShape, rotation: f64) -> NetLabel {
    NetLabel {
        shape,
        ..NetLabel::new(
            LabelKind::Global,
            Text {
                text: "Bus_7".into(),
                position: Point::from_mm(40.0, 30.0),
                rotation,
                style: TextStyle {
                    height: mm(2.0),
                    thickness: mm(0.2),
                    ..TextStyle::default()
                },
                visible: true,
            },
        )
    }
}

fn stroke_style(height: f32, thickness: f32) -> StrokeStyle {
    StrokeStyle {
        height,
        width: height,
        thickness,
        bold: false,
        italic: false,
        mirrored: false,
        rotation: 0.0,
        anchor: Anchor {
            h: HAlign::Left,
            v: VAlign::Bottom,
        },
        metrics: TextMetrics::KiCad,
        fit: 0.0,
        line_spacing: 1.0,
    }
}

/// PV-DRAW-3.9: the flag of a global label for each shape and direction, from the width of
/// its text: 2 mm letters with a 0.2 mm pen.
#[test]
fn global_label_flags_are_a_box_with_noses() {
    let text = line_width("Bus_7", &stroke_style(2.0, 0.2));
    // The text less a fifth of a glyph, three pens, a margin of 0.75 on both sides, one pen.
    let body = (text - 0.4) + 0.6 + 1.5 + 0.2;
    let (half, nose) = (1.0 + 0.75 + 0.2, 1.0 + 0.75);
    for (shape, near_nose, far_nose) in [
        (LabelShape::Input, true, false),
        (LabelShape::Output, false, true),
        (LabelShape::Bidirectional, true, true),
        (LabelShape::TriState, true, true),
        (LabelShape::Passive, false, false),
    ] {
        let start = if near_nose { nose } else { 0.0 };
        let end = start + body;
        let mut corners = vec![(start, half), (end, half), (end, -half), (start, -half)];
        if near_nose {
            corners.push((0.0, 0.0));
        }
        if far_nose {
            corners.push((end + nose, 0.0));
        }
        let text_at = (0.75 + if near_nose { 1.5 } else { 0.0 }, -0.143);
        // Along and up on the sheet, the text's angle and its side of the anchor.
        for (spin, along, up, angle, align) in [
            (0.0, [1.0, 0.0], [0.0, 1.0], 0.0, HAlign::Left),
            (90.0, [0.0, 1.0], [-1.0, 0.0], 90.0, HAlign::Left),
            (180.0, [-1.0, 0.0], [0.0, 1.0], 0.0, HAlign::Right),
            (-90.0, [0.0, -1.0], [-1.0, 0.0], 90.0, HAlign::Right),
        ] {
            let at = |(a, u): (f32, f32)| {
                [
                    40.0 + along[0] * a + up[0] * u,
                    30.0 + along[1] * a + up[1] * u,
                ]
            };
            let sheet = Sheet {
                labels: vec![global(shape, spin)],
                ..Sheet::default()
            };
            let drawing = sheet_drawing(&sheet, &SheetTheme::kicad());
            let [flag, text] = &drawing.layers[0].items[..] else {
                panic!("a flag and its text: {:?}", drawing.layers[0].items);
            };
            let Prim::Stroke {
                points: outline,
                closed: true,
                ..
            } = &flag.prim
            else {
                panic!("{flag:?}");
            };
            let Prim::Text {
                position,
                rotation,
                anchor,
                ..
            } = &text.prim
            else {
                panic!("{text:?}");
            };
            // A flat end may hold the point in its middle.
            let got: Vec<[f32; 2]> = outline
                .iter()
                .copied()
                .filter(|p| {
                    let flat = [(start, 0.0), (end, 0.0)].map(at);
                    !flat.iter().any(|f| near(*f, *p))
                })
                .collect();
            let want: Vec<[f32; 2]> = corners.iter().map(|c| at(*c)).collect();
            same_corners(&got, &want);
            assert!(near(*position, at(text_at)), "{shape:?} {spin}: {text:?}");
            assert_eq!(
                (*rotation, anchor.h, anchor.v),
                (angle, align, VAlign::Middle),
                "{shape:?} {spin}"
            );
        }
    }
}

/// PV-FONT-4: line breaks of a wrapped text box.
#[test]
fn text_boxes_wrap_greedily_at_gaps() {
    let wrap =
        |text: &str, column: f32| wrap_words(text, column, 0.0, |s| s.chars().count() as f32);
    for (text, column, want) in [
        // As many words as fit exactly, no more.
        ("one two three", 7.0, "one two\nthree"),
        ("one two three", 6.9, "one\ntwo\nthree"),
        ("one two three", 13.0, "one two three"),
        // The whole gap is dropped at a break and kept inside a line.
        ("on   to   it", 7.0, "on   to\nit"),
        // A gap at the start of a line stays, one at its end does not.
        ("  ab cd", 7.0, "  ab cd"),
        ("ab ", 9.0, "ab"),
        // A gap wider than the box is still one gap.
        ("ab        cd", 3.0, "ab\ncd"),
        // An overlong word stands alone; what follows starts anew.
        ("a toolongword b c", 5.0, "a\ntoolongword\nb c"),
        // Each paragraph starts at the full width, empty ones stay.
        ("ab cd\n\nef gh", 4.0, "ab\ncd\n\nef\ngh"),
        // Markup holds its words together, also when nested; a plain brace does not.
        ("V_{a b} x", 7.0, "V_{a b}\nx"),
        ("~{p _{q r} s} t u", 13.0, "~{p _{q r} s}\nt u"),
        ("{ab cd} ef", 4.0, "{ab\ncd}\nef"),
        ("^{open and on", 3.0, "^{open and on"),
    ] {
        assert_eq!(wrap(text, column), want, "{text:?} in {column}");
    }
}

/// PV-FONT-1.6: where text goes on after a tab.
#[test]
fn a_tab_ends_on_a_column_past_the_text() {
    let style = stroke_style(1.5, 0.1);
    let space = StrokeFont::get().advance(' ');
    let width = |s: &str| line_width(s, &style);
    // The column counts the characters before the tab…
    for (text, column) in [("\t", 4.0), ("abc\t", 4.0), ("abcd\t", 8.0), ("\t\t", 8.0)] {
        let want = 1.5 * (column - 1.0 + space);
        assert!(
            (width(text) - want).abs() < 1e-4,
            "{text:?}: {}",
            width(text)
        );
    }
    // …unless wide letters already reach past it: M is wider than a column.
    let three = width("MMMMMMMMMMMMMMM");
    let after = width("MMMMMMMMMMMMMMM\t");
    let columns = after / 1.5 + 1.0 - space;
    assert!(
        after > three && after - three <= 6.0 + 1e-4,
        "{three} {after}"
    );
    assert!((columns / 4.0 - (columns / 4.0).round()).abs() < 1e-4);
    // Text after a tab counts on from its column.
    let twice = width("a\tbcde\t") / 1.5 + 1.0 - space;
    assert!((twice - 12.0).abs() < 1e-4, "{twice}");
    // Nothing is drawn for it.
    let drawn = |s: &str| layout(s, [0.0, 0.0], &style).strokes.len();
    assert_eq!(drawn("a\tb"), drawn("ab"));
}

/// PV-DRAW-3.4: page border, zone marks every 50 mm and their labels on an A4 sheet.
#[test]
fn the_default_frame_has_a_border_and_zones() {
    let sheet = Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        ..Sheet::default()
    };
    let d = sheet_drawing(&sheet, &SheetTheme::kicad());
    let prims: Vec<&Prim> = d.layers[0].items.iter().map(|i| &i.prim).collect();
    let stroke = |want: &[[f32; 2]]| {
        prims.iter().any(|p| match p {
            Prim::Stroke { points, .. } => {
                points.len() == want.len()
                    && want.iter().all(|w| points.iter().any(|q| near(*q, *w)))
            }
            _ => false,
        })
    };
    for m in [10.0, 12.0] {
        let (r, t) = (297.0 - m, 210.0 - m);
        assert!(stroke(&[[m, m], [r, m], [r, t], [m, t]]), "border at {m}");
    }
    // Columns are counted from the left, rows from the top.
    for x in [60.0, 110.0, 160.0, 210.0, 260.0] {
        assert!(stroke(&[[x, 10.0], [x, 12.0]]), "{x} below");
        assert!(stroke(&[[x, 198.0], [x, 200.0]]), "{x} above");
    }
    for y in [150.0, 100.0, 50.0] {
        assert!(stroke(&[[10.0, y], [12.0, y]]), "{y} left");
        assert!(stroke(&[[285.0, y], [287.0, y]]), "{y} right");
    }
    let labels = |s: &str| -> Vec<[f32; 2]> {
        prims
            .iter()
            .filter_map(|p| match p {
                Prim::Text { text, position, .. } if text == s => Some(*position),
                _ => None,
            })
            .collect()
    };
    same_corners(&labels("2"), &[[85.0, 11.0], [85.0, 199.0]]);
    same_corners(&labels("B"), &[[11.0, 125.0], [286.0, 125.0]]);
    // The last column and row are shorter; their labels stand in the middle of what is there.
    same_corners(&labels("6"), &[[273.5, 11.0], [273.5, 199.0]]);
    same_corners(&labels("D"), &[[11.0, 30.0], [286.0, 30.0]]);
    assert_eq!((labels("6").len(), labels("7").len()), (2, 0));
    assert_eq!((labels("D").len(), labels("E").len()), (2, 0));
}

/// PV-DRAW-3.4: the title block of a sheet with everything set stays in its corner, and every
/// value inside its cell, however long.
#[test]
fn the_title_block_is_a_table_in_the_corner() {
    let long = "a very long name of a sheet file that does not fit its cell.kicad_sch";
    let mut sheet = Sheet {
        paper: Some(Size::new(mm(297.0), mm(210.0))),
        file_name: long.into(),
        ..Sheet::default()
    };
    for (key, value) in [
        ("title", "Two\nlines"),
        ("date", "2026-03-04"),
        ("revision", "C"),
        ("sheet_number", "2"),
        ("company", "Company name"),
        ("comment9", "The ninth"),
    ] {
        sheet.title_block.insert(key.into(), value.into());
    }
    let block = |sheet: &Sheet| {
        let d = sheet_drawing_in(sheet, "/", &SheetTheme::kicad());
        let mut cells = Vec::new();
        let mut texts = Vec::new();
        for item in &d.layers[0].items {
            let b = item.bounds();
            match &item.prim {
                Prim::Stroke { closed: true, .. } if b.min[0] > 100.0 => cells.push(b),
                Prim::Text { text, .. }
                    if b.min[0] > 184.0
                        && b.min[1] > 11.8
                        && b.max[1] < 100.0
                        && b.max[0] < 285.2 =>
                {
                    texts.push((text.clone(), b));
                }
                _ => {}
            }
        }
        (cells, texts)
    };
    let (cells, texts) = block(&sheet);
    // Note, company, title, sheet and date, and the row of four.
    assert_eq!(cells.len(), 1 + 1 + 1 + 2 + 4);
    let said: Vec<&str> = texts.iter().map(|(t, _)| t.as_str()).collect();
    for want in [
        "Title",
        "Two lines",
        "Date",
        "2026-03-04",
        "Revision",
        "C",
        "Size",
        "A4",
        "Sheet",
        "/",
        "File",
        long,
        "Page",
        "2",
        "Company",
        "Company name",
        "Note",
        "The ninth",
    ] {
        assert!(said.contains(&want), "missing {want}: {said:?}");
    }
    for (text, b) in &texts {
        let holds = |c: &&ecad_draw::Bounds| c.contains(b.min) && c.contains(b.max);
        assert_eq!(cells.iter().filter(holds).count(), 1, "{text}: {b:?}");
    }
    for c in &cells {
        assert!(c.min[0] > 184.8 && c.max[0] < 285.2, "{c:?}");
        assert!(c.min[1] > 11.8 && c.max[1] < 60.0, "{c:?}");
    }
    // A bare sheet has the three standing rows.
    let bare = Sheet {
        paper: sheet.paper,
        ..Sheet::default()
    };
    assert_eq!(block(&bare).0.len(), 7);
    // A page with no room for a block has none, and draws without trouble.
    let slip = Sheet {
        paper: Some(Size::new(mm(30.0), mm(26.0))),
        ..bare
    };
    let d = sheet_drawing(&slip, &SheetTheme::kicad());
    let title = |i: &ecad_draw::Item| matches!(&i.prim, Prim::Text { text, .. } if text == "Title");
    assert!(!d.layers[0].items.iter().any(title));
}
