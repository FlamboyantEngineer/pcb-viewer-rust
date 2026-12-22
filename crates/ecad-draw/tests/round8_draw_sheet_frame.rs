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
