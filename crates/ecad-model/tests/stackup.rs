//! The stack-up as a list to look at and edit.

use ecad_model::board::{Board, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Point, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::stackup::{
    DielectricKind, KnownMaterial, StackLayer, Stackup, SurfaceFinish, ViaKind, ViaSpan, moved_span,
};

fn via(from: Layer, to: Layer, drill: f64) -> Via {
    Via {
        position: Point::ZERO,
        diameter: mm(drill * 2.0),
        drill: mm(drill),
        span: LayerSpan { from, to },
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
    }
}

fn board(layers: usize) -> Board {
    let stack = Stackup::standard(layers, mm(1.6));
    Board {
        thickness: mm(1.6),
        stackup: stack.layers.into_iter().map(|l| l.entry).collect(),
        copper_layer_count: layers as u8,
        ..Board::default()
    }
}

/// PV-BOARD-11.1, PV-BOARD-11.2
#[test]
fn a_board_without_a_stack_gets_the_usual_one() {
    for layers in [1, 2, 4, 6, 16] {
        let empty = Board {
            thickness: mm(1.6),
            copper_layer_count: layers,
            ..Board::default()
        };
        let stack = empty.stack();
        assert!(stack.assumed);
        assert_eq!(stack.thickness(), mm(1.6), "{layers} layers");
        assert!(stack.issues().is_empty(), "{:?}", stack.issues());
    }
    let known = board(4);
    assert!(!known.stack().assumed);
    let was: Vec<_> = known.stack().layers.iter().map(|l| l.was).collect();
    let all: Vec<_> = (0..known.stackup.len()).map(Some).collect();
    assert_eq!(was, all);
}

/// PV-BOARD-11.2
#[test]
fn a_finish_with_only_a_name_is_on_both_sides() {
    let named = Board {
        finish: Some("OSP".to_owned()),
        ..board(2)
    };
    let expected = SurfaceFinish {
        name: "OSP".to_owned(),
        ..SurfaceFinish::default()
    };
    assert_eq!(
        named.stack().finish,
        [Some(expected.clone()), Some(expected)]
    );
}

fn texts(stack: &Stackup) -> Vec<String> {
    stack.issues().into_iter().map(|i| i.text).collect()
}

/// PV-BOARD-11.3
#[test]
fn faults_are_found_and_old_ones_do_not_block() {
    let old = board(4).stack();
    let gap = old
        .layers
        .iter()
        .position(|l| l.entry.kind == Some(DielectricKind::Core))
        .unwrap();
    let mut bad = old.clone();
    bad.layers[gap].entry.thickness = 0;
    bad.layers[gap].entry.dielectric_constant = Some(0.5);
    bad.layers[gap].entry.loss_tangent = Some(f64::NAN);
    let errors = bad.check_change(&old).unwrap_err();
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert_eq!(bad.check_change(&bad), Ok(()));

    let mut shorted = old.clone();
    shorted.layers.remove(gap);
    let errors = shorted.check_change(&old).unwrap_err();
    assert!(errors[0].contains("Nothing insulates"), "{errors:?}");

    let mut lopsided = old.clone();
    lopsided.layers[gap - 2].entry.thickness += mm(0.2);
    assert_eq!(lopsided.check_change(&old), Ok(()));
    assert!(texts(&lopsided)[0].contains("not symmetric"));
}

/// PV-BOARD-11.3
#[test]
fn the_outer_copper_and_the_origins_stay() {
    let old = board(4).stack();
    let copper = old.copper();
    let mut gone = old.clone();
    gone.layers.drain(copper[0]..copper[1]);
    let errors = gone.check_change(&old).unwrap_err();
    assert!(errors.iter().any(|e| e.contains("outer")), "{errors:?}");

    let mut twice = old.clone();
    let copy = twice.layers[copper[1] - 1].clone();
    twice.layers.insert(copper[1], copy);
    assert!(twice.check_change(&old).unwrap_err()[0].contains("twice"));

    let mut unknown = old.clone();
    unknown.layers[0].was = Some(99);
    assert!(unknown.check_change(&old).unwrap_err()[0].contains("no layer 99"));
}

/// PV-BOARD-11.4
#[test]
fn copper_moves_down_when_a_layer_is_added() {
    let old = board(4).stack();
    let mut new = old.clone();
    let at = new.copper()[1];
    let layer = |material, thickness| StackLayer {
        was: None,
        entry: StackEntry {
            material,
            thickness,
            ..StackEntry::default()
        },
    };
    new.layers
        .insert(at + 1, layer(StackMaterial::Dielectric, mm(0.1)));
    new.layers
        .insert(at + 2, layer(StackMaterial::Copper, mm(0.035)));
    new.renumber();
    assert!(new.check_change(&old).is_ok(), "{:?}", new.issues());
    let moved = new.moved_copper(&old);
    assert_eq!(moved[1], (Layer::Copper(1), Some(Layer::Copper(1))));
    assert_eq!(moved[2], (Layer::Copper(2), Some(Layer::Copper(3))));
    assert_eq!(moved[3], (Layer::BOTTOM_COPPER, Some(Layer::BOTTOM_COPPER)));
    let span = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::Copper(2),
    };
    assert_eq!(moved_span(&moved, span).unwrap().to, Layer::Copper(3));
    let mut fewer = old.clone();
    fewer.layers.drain(at..at + 2);
    let moved = fewer.moved_copper(&old);
    assert_eq!(moved[1], (Layer::Copper(1), None));
    assert_eq!(moved[2], (Layer::Copper(2), Some(Layer::Copper(1))));
}

/// PV-BOARD-11.5
#[test]
fn vias_are_grouped_by_their_make() {
    let mut b = board(6);
    let (top, bottom) = (Layer::TOP_COPPER, Layer::BOTTOM_COPPER);
    let inner = Layer::Copper;
    b.vias = vec![
        via(top, bottom, 0.3),
        via(top, bottom, 0.3),
        via(top, inner(2), 0.3),
        via(inner(1), inner(4), 0.3),
    ];
    // The prepreg below the top is thinner than this hole is wide.
    for e in &mut b.stackup {
        if e.kind == Some(DielectricKind::Prepreg) {
            e.thickness = mm(0.07);
        }
    }
    b.vias.push(via(top, inner(1), 0.12));
    b.via_spans = vec![ViaSpan {
        name: "Blind 6:5".to_owned(),
        span: LayerSpan {
            from: inner(4),
            to: bottom,
        },
        kind: ViaKind::Blind,
    }];
    let types: Vec<_> = b.via_types().iter().map(|t| (t.kind, t.count)).collect();
    assert_eq!(
        types,
        [
            (ViaKind::Through, 2),
            (ViaKind::Blind, 1),
            (ViaKind::Buried, 1),
            (ViaKind::Micro, 1),
            (ViaKind::Blind, 0),
        ]
    );
    // The same hole through a thick layer is only a small blind one.
    for e in &mut b.stackup {
        if e.kind == Some(DielectricKind::Prepreg) {
            e.thickness = mm(0.3);
        }
    }
    assert_eq!(b.via_kind(&b.vias[4]), ViaKind::Blind);
}

/// PV-BOARD-11.6
#[test]
fn published_figures_are_found_by_name() {
    let named = |material, substance: &str| {
        let entry = StackEntry {
            material,
            substance: substance.to_owned(),
            ..StackEntry::default()
        };
        entry.known_material().map(|m| m.name.into_owned())
    };
    let of = |s| named(StackMaterial::Dielectric, s);
    assert_eq!(of("Rogers RO4350B").as_deref(), Some("RO4350B"));
    assert_eq!(of("FR4").as_deref(), Some("FR-4"));
    assert_eq!(of("FR408HR"), None);
    assert_eq!(of("Copper"), None);
    assert_eq!(of(""), None);
    assert_eq!(named(StackMaterial::Copper, "").as_deref(), Some("Copper"));
}

/// PV-BOARD-11.6
#[test]
fn own_materials_go_before_the_published_ones_and_leave_the_gaps_to_them() {
    let own = [
        KnownMaterial {
            name: "RO 4350B".into(),
            loss_tangent: Some(0.0031),
            ..KnownMaterial::default()
        },
        KnownMaterial {
            name: "PP-006".into(),
            dielectric_constant: Some(4.1),
            ..KnownMaterial::default()
        },
    ];
    let of = |material, substance: &str| {
        let entry = StackEntry {
            material,
            substance: substance.to_owned(),
            ..StackEntry::default()
        };
        entry.material_among(&own)
    };
    let rogers = of(StackMaterial::Dielectric, "RO4350B").unwrap();
    assert_eq!(rogers.loss_tangent, Some(0.0031));
    assert_eq!(rogers.dielectric_constant, Some(3.48));
    assert_eq!(rogers.properties.density_g_cm3, Some(1.86));
    let prepreg = of(StackMaterial::Dielectric, "pp-006").unwrap();
    assert_eq!(prepreg.dielectric_constant, Some(4.1));
    assert!(prepreg.properties.is_empty());
    assert_eq!(of(StackMaterial::Dielectric, "PP-0061"), None);
    assert_eq!(of(StackMaterial::Dielectric, ""), None);
    assert_eq!(of(StackMaterial::Copper, "PP-006").unwrap().name, "Copper");
}
