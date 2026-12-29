//! The side view of a stack-up.

use ecad_draw::stackup::{LAYERS_KEY, StackOptions, TEXT_KEY, VIAS_KEY, layer_color, side_view};
use ecad_draw::{Bounds, Drawing, Item, Owner, Prim};
use ecad_model::board::{Board, Via, ViaProtection};
use ecad_model::geometry::{Point, mm};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::stackup::{Stackup, TableOptions, length_text, summary, table, via_notes};

fn board() -> Board {
    let via = |from, to, filled| Via {
        span: LayerSpan { from, to },
        protection: ViaProtection {
            filled,
            capped: filled,
            ..ViaProtection::default()
        },
        ..Via::new(Point::ZERO, mm(0.6), mm(0.3))
    };
    let stack = Stackup::standard(4, mm(1.6));
    Board {
        thickness: mm(1.6),
        stackup: stack.layers.into_iter().map(|l| l.entry).collect(),
        copper_layer_count: 4,
        finish: Some("ENIG".to_owned()),
        vias: vec![
            via(Layer::TOP_COPPER, Layer::BOTTOM_COPPER, false),
            via(Layer::Copper(1), Layer::Copper(2), true),
        ],
        ..Board::default()
    }
}

fn draw(options: &StackOptions) -> Drawing {
    let b = board();
    side_view(&b.stack(), &b.via_types(), options)
}

/// The extent of the letters, where the bundled faces give it.
#[cfg(feature = "liberation-fonts")]
fn ink(item: &Item) -> Bounds {
    let mut out = Bounds::EMPTY;
    let shapes = ecad_draw::lettering::text_ink(&item.prim).unwrap_or_default();
    for p in shapes.iter().flatten().flatten() {
        out.include(*p);
    }
    out
}

#[cfg(not(feature = "liberation-fonts"))]
fn ink(item: &Item) -> Bounds {
    item.bounds()
}

fn texts(d: &Drawing) -> Vec<(String, Bounds)> {
    let items = d.layer(TEXT_KEY).unwrap().items.iter();
    items
        .filter_map(|i| match &i.prim {
            Prim::Text { text, .. } => Some((text.clone(), ink(i))),
            _ => None,
        })
        .collect()
}

fn assert_apart(texts: &[(String, Bounds)]) {
    for (i, (a, box_a)) in texts.iter().enumerate() {
        for (b, box_b) in &texts[i + 1..] {
            assert!(!box_a.intersects(box_b), "{a} lies over {b}");
        }
    }
}

fn extent(d: &Drawing, key: &str, owner: Owner) -> Bounds {
    let mut out = Bounds::EMPTY;
    for i in &d.layer(key).unwrap().items {
        if i.owner == Some(owner) {
            out.union(&i.bounds());
        }
    }
    out
}

/// PV-DRAW-8.1, PV-DRAW-8.3
#[test]
fn layers_lie_on_each_other_and_vias_reach_their_ends() {
    let d = draw(&StackOptions::default());
    let stack = board().stack();
    // The pen of the hatch reaches a little over its layer.
    let mut last = f32::MAX;
    for i in 0..stack.layers.len() {
        let b = extent(&d, LAYERS_KEY, Owner::StackLayer(i));
        assert!(b.max[1] <= last + 0.15, "layer {i} overlaps the one above");
        last = b.min[1];
    }
    let copper = stack.copper();
    let row = |n: usize| extent(&d, LAYERS_KEY, Owner::StackLayer(copper[n]));
    let through = extent(&d, VIAS_KEY, Owner::Via(0));
    assert!((through.max[1] - row(0).max[1]).abs() < 0.1);
    assert!((through.min[1] - row(3).min[1]).abs() < 0.1);
    let buried = extent(&d, VIAS_KEY, Owner::Via(1));
    assert!((buried.max[1] - row(1).max[1]).abs() < 0.1);
    assert!((buried.min[1] - row(2).min[1]).abs() < 0.1);
}

/// PV-DRAW-8.1
#[test]
fn a_list_gets_the_colours_of_the_picture() {
    let (d, stack) = (draw(&StackOptions::default()), board().stack());
    let layers = d.layer(LAYERS_KEY).unwrap();
    for (i, layer) in stack.layers.iter().enumerate() {
        let mut items = layers.items.iter();
        let band = items.find(|item| item.owner == Some(Owner::StackLayer(i)));
        assert_eq!(band.unwrap().color, Some(layer_color(&layer.entry)));
    }
}

/// PV-DRAW-8.2
#[test]
fn true_scale_keeps_the_ratio_of_thicknesses() {
    let d = draw(&StackOptions {
        true_scale: true,
        ..StackOptions::default()
    });
    let stack = board().stack();
    let copper = stack.copper()[0];
    let height = |i| extent(&d, LAYERS_KEY, Owner::StackLayer(i)).size()[1];
    let drawn = height(copper + 1) / height(copper);
    let real = stack.layers[copper + 1].entry.thickness as f32 / mm(0.035) as f32;
    assert!((drawn / real - 1.0).abs() < 0.02, "{drawn} {real}");
}

/// PV-DRAW-8.4, PV-DRAW-8.5
#[test]
fn texts_say_what_is_there_and_do_not_overlap() {
    for true_scale in [false, true] {
        let d = draw(&StackOptions {
            true_scale,
            ..StackOptions::default()
        });
        let texts = texts(&d);
        let has = |s: &str| texts.iter().any(|(t, _)| t == s);
        for wanted in [
            "Buried",
            "L2 to L3",
            "Hole 300 µm",
            "filled, capped",
            "Finish: ENIG",
            "35 µm",
            "1.0 oz",
            "Prepreg",
        ] {
            assert!(has(wanted), "{wanted} is missing");
        }
        assert_apart(&texts);
    }
}

/// PV-DRAW-8.4
#[test]
fn long_names_in_capitals_keep_clear_of_the_next_column() {
    let mut stack = board().stack();
    let dielectric = stack.copper()[0] + 1;
    let e = &mut stack.layers[dielectric].entry;
    e.substance = "TACONIC TLY-5 COPPER CLAD LAMINATE WOVEN GLASS".to_owned();
    e.thickness_locked = true;
    e.properties.description = Some("MADE FOR\nMMWAVE WWWW".to_owned());
    e.properties.manufacturer = Some("WWW MMM WWW MMM WWW".to_owned());
    let d = side_view(&stack, &board().via_types(), &StackOptions::default());
    let texts = texts(&d);
    assert!(texts.len() > 50);
    for (text, _) in &texts {
        assert!(!text.contains('\n'), "{text:?} takes two rows");
    }
    assert_apart(&texts);
}

/// PV-DRAW-8.4
#[test]
fn the_picture_has_every_cell_of_the_table_and_every_note() {
    let texts = texts(&draw(&StackOptions::default()));
    let has = |wanted: &str| texts.iter().any(|(t, _)| t == wanted);
    let (b, stack) = (board(), board().stack());
    let options = TableOptions {
        typical: true,
        ..TableOptions::default()
    };
    let columns = table(&stack, &options);
    let cells = columns.iter().flat_map(|c| &c.cells);
    let cells = cells.map(|c| c.text.clone()).filter(|t| !t.is_empty());
    let notes = b.via_types();
    let notes = notes.iter().flat_map(|v| via_notes(&stack, v, false));
    for wanted in cells.chain(notes).chain(summary(&stack, false)) {
        assert!(has(&wanted), "{wanted} is missing");
    }
}

/// PV-DRAW-8.5
#[test]
fn published_figures_are_italic_and_can_be_left_out() {
    let count = |typical| {
        let d = draw(&StackOptions {
            typical,
            ..StackOptions::default()
        });
        let items = d.layer(TEXT_KEY).unwrap().items.iter();
        items
            .filter(|i| matches!(i.prim, Prim::Text { italic: true, .. }))
            .count()
    };
    assert!(count(true) > 10);
    let own = ecad_model::stackup::KnownMaterial {
        name: "FR4".into(),
        properties: ecad_model::stackup::MaterialProperties {
            density_g_cm3: Some(1.777),
            ..Default::default()
        },
        ..Default::default()
    };
    let d = draw(&StackOptions {
        materials: vec![own],
        ..StackOptions::default()
    });
    assert!(texts(&d).iter().any(|(t, _)| t == "1.777"));
    assert_eq!(count(false), 0);
}

/// PV-DRAW-8.6
#[test]
fn an_empty_stack_and_too_many_vias_draw() {
    let empty = side_view(&Stackup::default(), &[], &StackOptions::default());
    assert!(!empty.frame.is_empty());
    let d = draw(&StackOptions {
        max_vias: 1,
        table: false,
        mils: true,
        ..StackOptions::default()
    });
    let texts = texts(&d);
    assert!(texts.iter().any(|(t, _)| t.starts_with("1 more make")));
    assert!(texts.iter().any(|(t, _)| t == "Hole 11.811 mil"));
}

fn compact(width: f32, max_vias: usize) -> Drawing {
    draw(&StackOptions {
        compact: Some(width),
        max_vias,
        ..StackOptions::default()
    })
}

/// PV-DRAW-8.8
#[test]
fn a_compact_picture_keeps_its_width_and_one_line_for_each_layer() {
    let stack = board().stack();
    for width in [40.0, 60.0, 110.0] {
        let d = compact(width, 4);
        assert!((d.frame.size()[0] - width).abs() < 0.5, "{:?}", d.frame);
        let texts = texts(&d);
        assert_apart(&texts);
        for (i, layer) in stack.layers.iter().enumerate() {
            let band = extent(&d, LAYERS_KEY, Owner::StackLayer(i));
            let words = extent(&d, TEXT_KEY, Owner::StackLayer(i));
            assert!((band.center()[1] - words.center()[1]).abs() < 1.0);
            if layer.entry.thickness > 0 {
                let thickness = length_text(layer.entry.thickness, false);
                assert!(texts.iter().any(|(t, _)| *t == thickness), "{thickness}");
            }
        }
    }
}

/// PV-DRAW-8.8
#[test]
fn a_compact_picture_shortens_names_and_counts_vias_without_room() {
    let mut stack = board().stack();
    stack.layers[2].entry.name = "Signal layer of the front side".to_owned();
    let options = StackOptions {
        compact: Some(60.0),
        ..StackOptions::default()
    };
    let d = side_view(&stack, &board().via_types(), &options);
    let all = texts(&d);
    assert!(
        all.iter()
            .any(|(t, _)| t.starts_with("Sig") && t.ends_with('…'))
    );
    assert!(all.iter().any(|(t, _)| t == "L1 to L4"));
    assert!(all.iter().all(|(t, _)| !t.contains("more make")));
    for (d, note) in [
        (compact(60.0, 1), "1 more make of vias is not drawn"),
        (compact(0.0, 4), "more makes of vias are not drawn"),
    ] {
        let all = texts(&d);
        assert!(all.iter().any(|(t, _)| t.contains(note)), "{all:?}");
        assert_apart(&all);
    }
    let odd = compact(f32::NAN, 0);
    assert!(odd.frame.size()[0].is_finite() && !odd.frame.is_empty());
}
