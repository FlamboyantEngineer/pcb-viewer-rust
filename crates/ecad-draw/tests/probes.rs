//! PV-DRAW-3.15: probes of a circuit simulation on a sheet.

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{DrawLayer, Owner, Prim};
use ecad_model::geometry::{Color, Point, mm};
use ecad_model::schematic::{Sheet, SimProbe, SimProbeKind};

fn probe(kind: SimProbeKind, x: f64) -> SimProbe {
    SimProbe {
        kind,
        position: Point::new(mm(x), mm(10.0)),
        name: "OUT".into(),
        value: String::new(),
        color: None,
        inactive: false,
        uid: None,
    }
}

#[test]
fn an_inactive_probe_fades_into_the_paper_of_its_sheet() {
    let sheet = Sheet {
        background: Some(Color {
            r: 20,
            g: 20,
            b: 30,
            a: 255,
        }),
        probes: [false, true]
            .map(|inactive| SimProbe {
                inactive,
                ..probe(SimProbeKind::Voltage, 10.0)
            })
            .into(),
        ..Sheet::default()
    };
    let drawing = sheet_drawing(&sheet, &SheetTheme::kicad());
    let items = drawing.layers[0].items.iter();
    let flags = items.filter(|i| matches!(i.prim, Prim::Fill { .. }));
    let light: Vec<u32> = flags
        .map(|i| i.color.unwrap().0[..3].iter().map(|v| u32::from(*v)).sum())
        .collect();
    assert!(light[1] < light[0], "{light:?}");
}

#[test]
fn a_probe_is_a_flag_at_its_point_with_its_texts() {
    let sheet = Sheet {
        probes: vec![
            SimProbe {
                value: "3.3 V".into(),
                color: Some(Color {
                    r: 255,
                    g: 0,
                    b: 0,
                    a: 255,
                }),
                ..probe(SimProbeKind::Voltage, 10.0)
            },
            SimProbe {
                inactive: true,
                ..probe(SimProbeKind::Current, 40.0)
            },
        ],
        ..Sheet::default()
    };
    for theme in [SheetTheme::kicad(), SheetTheme::altium()] {
        let drawing = sheet_drawing(&sheet, &theme);
        let texts = |owner| {
            let items = drawing.layers[0].items.iter();
            let items = items.filter(move |i| i.owner == Some(owner));
            let texts = items.filter_map(|i| match &i.prim {
                Prim::Text { text, .. } => Some(text.clone()),
                _ => None,
            });
            texts.collect::<Vec<_>>()
        };
        assert_eq!(texts(Owner::Probe(0)), ["V", "OUT  3.3 V"]);
        assert_eq!(texts(Owner::Probe(1)), ["I", "OUT"]);
        // The flag touches the point and can be picked there.
        let hit = drawing.hit([10.1, 10.1], 0.2, |_: &DrawLayer| true);
        assert_eq!(hit.first(), Some(&Owner::Probe(0)));
        let fills: Vec<_> = drawing.layers[0]
            .items
            .iter()
            .filter(|i| matches!(i.prim, Prim::Fill { .. }))
            .map(|i| i.color.unwrap().0)
            .collect();
        assert_eq!(fills[0], [255, 0, 0, 255]);
        // An inactive probe is closer to the paper than an active one.
        assert!(fills[1][1] > 100, "{fills:?}");
    }
}
