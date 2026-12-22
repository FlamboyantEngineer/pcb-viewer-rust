//! Symbol fields: unit letters and the designator of a sheet instance.

use ecad_draw::Prim;
use ecad_draw::sheet::{SheetTheme, sheet_drawing_in};
use ecad_model::geometry::{Fill, Point, Stroke, Text, TextMetrics, TextStyle, mm};
use ecad_model::schematic::{BoxMargins, Field, FieldRole, SchSymbol, SchTextBox, Sheet};

fn text(s: &str) -> Text {
    Text {
        text: s.into(),
        position: Point::ZERO,
        rotation: 0.0,
        style: TextStyle::default(),
        visible: true,
    }
}

fn field(name: &str, value: &str, role: FieldRole) -> Field {
    Field {
        name: name.into(),
        text: text(value),
        role,
        show_name: false,
    }
}

fn shown(symbol: SchSymbol, path: &str) -> Vec<String> {
    let s = Sheet {
        symbols: vec![symbol],
        ..Sheet::default()
    };
    sheet_drawing_in(&s, path, &SheetTheme::kicad()).layers[0]
        .items
        .iter()
        .filter_map(|i| match &i.prim {
            Prim::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// DS8-4: the letters go on after Z, so that no unit of a large part looks like a whole part.
#[test]
fn units_after_the_twenty_sixth_have_two_letters() {
    for (unit, letters) in [
        (1, "A"),
        (26, "Z"),
        (27, "AA"),
        (28, "AB"),
        (52, "AZ"),
        (53, "BA"),
        (702, "ZZ"),
        (703, "AAA"),
        (0, ""),
    ] {
        let symbol = SchSymbol {
            designator: "U1".into(),
            unit,
            unit_count: 800,
            fields: vec![field("Reference", "U1", FieldRole::Reference)],
            ..SchSymbol::default()
        };
        assert_eq!(shown(symbol, ""), [format!("U1{letters}")], "unit {unit}");
    }
}

/// KS8-1: `${REFERENCE}`, which a reader leaves in the fields of a sheet used more than once,
/// is the designator the symbol has in the instance drawn.
#[test]
fn a_reference_variable_names_the_designator_of_the_instance() {
    let mut symbol = SchSymbol {
        designator: "R1".into(),
        fields: vec![
            field("Label", "TP_${REFERENCE}/${Reference}", FieldRole::Other),
            field("Note", "${VALUE}${", FieldRole::Other),
        ],
        text_boxes: vec![SchTextBox {
            min: Point::ZERO,
            max: Point::from_mm(50.0, 10.0),
            text: text("near ${REFERENCE}"),
            margins: BoxMargins::default(),
            stroke: Stroke::default(),
            fill: Fill::None,
        }],
        ..SchSymbol::default()
    };
    for (path, designator) in [("/A", "R1"), ("/B", "R2")] {
        symbol
            .instance_designators
            .insert(path.into(), designator.into());
    }
    for (path, designator) in [("/A", "R1"), ("/B", "R2"), ("", "R1")] {
        assert_eq!(
            shown(symbol.clone(), path),
            [
                format!("near {designator}"),
                format!("TP_{designator}/{designator}"),
                "${VALUE}${".to_owned(),
            ],
            "{path}"
        );
    }
    // Altium has no such variables.
    symbol.fields[0].text.style.metrics = TextMetrics::Altium;
    symbol.fields[0].text.style.height = mm(1.0);
    assert!(shown(symbol, "/B").contains(&"TP_${REFERENCE}/${Reference}".to_owned()));
}
