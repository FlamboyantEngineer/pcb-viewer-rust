//! Title blocks and frames of sheets.

use ecad_draw::sheet::{SheetTheme, sheet_drawing, sheet_drawing_in};
use ecad_draw::{Item, Prim};
use ecad_model::geometry::{Point, Size, Text, TextMetrics, TextStyle, mm};
use ecad_model::schematic::{PageFrame, Sheet};

fn paper(width: f64, height: f64) -> Sheet {
    Sheet {
        paper: Some(Size::new(mm(width), mm(height))),
        ..Sheet::default()
    }
}

fn altium_sheet(entries: &[(&str, &str)]) -> Sheet {
    let mut s = paper(297.0, 210.0);
    s.frame = Some(PageFrame {
        border: true,
        title_block: true,
        zones_x: 1,
        zones_y: 1,
        margin: mm(5.08),
        color: None,
        text_height: 0,
        text_font: None,
    });
    for (k, v) in entries {
        s.title_block.insert((*k).into(), (*v).into());
    }
    s
}

fn special(name: &str) -> Text {
    Text {
        text: name.into(),
        position: Point::from_mm(1.0, 1.0),
        rotation: 0.0,
        style: TextStyle {
            metrics: TextMetrics::Altium,
            ..TextStyle::default()
        },
        visible: true,
    }
}

fn texts(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|i| match &i.prim {
            Prim::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// DS8-2: a reader keeps the source parameter (`Title`) and adds the resolved value under the
/// canonical key (`title`). The title block and the special strings show the resolved one.
#[test]
fn altium_title_blocks_show_the_resolved_value() {
    let mut s = altium_sheet(&[
        ("Title", "=ProjectTitle"),
        ("title", "Resolved title"),
        ("Revision", "=Prefix"),
        ("revision", "Resolved revision"),
        ("DocumentNumber", "=Prefix"),
        ("document_number", "Resolved number"),
        ("DrawnBy", "=Author"),
        ("drawn_by", "Resolved author"),
    ]);
    for name in ["=Title", "=revision", "=DocumentNumber", "=DRAWNBY"] {
        s.texts.push(special(name));
    }
    let d = sheet_drawing(&s, &SheetTheme::altium());
    let shown = texts(&d.layers[0].items);
    for value in ["title", "revision", "number", "author"] {
        let value = format!("Resolved {value}");
        let times = shown.iter().filter(|t| **t == value).count();
        assert_eq!(times, 2, "{value}: {shown:?}");
    }
    assert!(!shown.iter().any(|t| t.starts_with('=')), "{shown:?}");
}

/// DS8-2: without a resolved value, or with an empty one, the source parameter is shown.
#[test]
fn altium_title_blocks_fall_back_to_the_source_parameter() {
    let mut s = altium_sheet(&[
        ("title", ""),
        ("Title", "Plain title"),
        ("DocumentNumber", "N-1"),
    ]);
    s.texts = vec![special("=Title"), special("=documentnumber")];
    let d = sheet_drawing(&s, &SheetTheme::altium());
    let shown = texts(&d.layers[0].items);
    for value in ["Plain title", "N-1"] {
        let times = shown.iter().filter(|t| **t == value).count();
        assert_eq!(times, 2, "{value}: {shown:?}");
    }
}

/// DS8-12: the page number in an Altium frame is the one of the sheet instance drawn.
#[test]
fn altium_title_blocks_show_the_page_of_the_instance() {
    let mut s = altium_sheet(&[
        ("SheetNumber", "*"),
        ("sheet_number", "33"),
        ("sheet_number:/x", "77"),
    ]);
    s.texts = vec![special("=SheetNumber")];
    for (path, page, other) in [("/x", "77", "33"), ("", "33", "77")] {
        let d = sheet_drawing_in(&s, path, &SheetTheme::altium());
        let shown = texts(&d.layers[0].items);
        let times = shown.iter().filter(|t| **t == page).count();
        assert_eq!(times, 2, "{path}: {shown:?}");
        assert!(!shown.contains(&other), "{path}: {shown:?}");
    }
}

/// The letter height of the title `title` and the right end of its box.
fn title(title: &str) -> (f32, f32) {
    let mut s = paper(297.0, 210.0);
    s.title_block.insert("title".into(), title.into());
    let d = sheet_drawing(&s, &SheetTheme::kicad());
    d.layers[0]
        .items
        .iter()
        .filter(|i| i.bounds().min[0] > 185.0)
        .find_map(|i| match &i.prim {
            Prim::Text {
                height, bold: true, ..
            } => Some((*height, i.bounds().max[0])),
            _ => None,
        })
        .expect("the title")
}

/// DS8-10: a value is measured as it is drawn: a tab is a space and markup takes no room.
#[test]
fn titles_with_tabs_and_markup_fit_their_cell() {
    let cell_end = 285.0;
    let tabs = title("A\tB\tC\tD\tE\tF\tG\tH\tI\tJ\tK\tL\tM\r\nN\tO\tP\tQ\tR\tS\tT\tU\tV\tW\tX");
    let spaces = title("A B C D E F G H I J K L M N O P Q R S T U V W X");
    assert!(tabs.1 <= cell_end, "{tabs:?}");
    assert_eq!(tabs, spaces);
    let marked = title("~{ACTIVE LOW} V_{CC} I_{OUT} x^{2} SOMETHING LONGER HERE");
    let plain = title("ACTIVE LOW VCC IOUT x2 SOMETHING LONGER HERE");
    assert!(marked.1 <= cell_end, "{marked:?}");
    assert!(marked.0 >= plain.0, "{marked:?} {plain:?}");
}

/// DS8-11: a page too small for the default frame gets the part that fits, never lines or
/// labels off the paper.
#[test]
fn the_default_frame_stays_on_a_tiny_page() {
    for (w, h) in [
        (5.0, 300.0),
        (300.0, 5.0),
        (15.0, 15.0),
        (20.0, 200.0),
        (22.0, 200.0),
        (24.0, 24.0),
        (25.0, 200.0),
        (40.0, 200.0),
    ] {
        let mut s = paper(w, h);
        s.file_name = "f".into();
        s.title_block.insert("title".into(), "T".into());
        let d = sheet_drawing(&s, &SheetTheme::kicad());
        for i in &d.layers[0].items {
            let b = i.bounds();
            assert!(
                b.min[0] >= -0.01
                    && b.min[1] >= -0.01
                    && b.max[0] <= w as f32 + 0.01
                    && b.max[1] <= h as f32 + 0.01,
                "{w} x {h}: {i:?}"
            );
            if let Prim::Stroke {
                points,
                closed: true,
                ..
            } = &i.prim
            {
                assert!(
                    points[2][0] > points[0][0] && points[2][1] > points[0][1],
                    "{w} x {h}: {points:?}"
                );
            }
        }
    }
}
