//! The stack-up as a list to look at and edit.

use ecad_model::Severity;
use ecad_model::board::{Board, Via, ViaMask};
use ecad_model::geometry::{Coord, Point, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{
    BuildOptions, DielectricKind, FinishSupport, KeptLayer, KnownMaterial, LayerField,
    MaterialProperties, StackIssue, StackIssueKind, StackLayer, Stackup, StackupSupport,
    SurfaceFinish, TableOptions, ViaKind, ViaSpan, length_text, moved_span, same_material, summary,
    table, via_notes,
};

fn via(from: Layer, to: Layer, drill: f64) -> Via {
    Via {
        span: LayerSpan { from, to },
        ..Via::new(Point::ZERO, mm(drill * 2.0), mm(drill))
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

fn kinds(issues: &[StackIssue]) -> Vec<StackIssueKind> {
    issues.iter().map(|i| i.kind).collect()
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
    assert_eq!(
        kinds(&errors),
        [
            StackIssueKind::NoThickness,
            StackIssueKind::Permittivity,
            StackIssueKind::LossTangent
        ]
    );
    assert!(errors.iter().all(|i| i.layer == Some(gap)));
    assert_eq!(bad.check_change(&bad), Ok(()));

    let mut shorted = old.clone();
    shorted.layers.remove(gap);
    let errors = shorted.check_change(&old).unwrap_err();
    assert_eq!(kinds(&errors), [StackIssueKind::NotInsulated]);
    for l in &mut shorted.layers {
        l.entry.name.clear();
    }
    let errors = shorted.check_change(&old).unwrap_err();
    assert_eq!(errors[0].text, "Nothing insulates Layer 5 from Layer 6");

    let mut lopsided = old.clone();
    lopsided.layers[gap - 2].entry.thickness += mm(0.2);
    assert_eq!(lopsided.check_change(&old), Ok(()));
    let issues = lopsided.issues();
    assert_eq!(kinds(&issues), [StackIssueKind::NotSymmetric]);
    assert_eq!(issues[0].severity, Severity::Warning);
}

/// PV-BOARD-11.3
#[test]
fn an_old_fault_stays_one_when_its_layer_is_renamed_or_moves_down() {
    let mut old = board(4).stack();
    let gap = old.copper()[0] + 1;
    old.layers[gap].entry.thickness = 0;
    let mut renamed = old.clone();
    renamed.layers[gap].entry.name = "PP outer".to_owned();
    assert_eq!(renamed.check_change(&old), Ok(()));

    for l in &mut old.layers {
        l.entry.name.clear();
    }
    let mut moved = old.clone();
    let added = StackLayer {
        was: None,
        entry: StackEntry {
            thickness: mm(0.1),
            ..StackEntry::default()
        },
    };
    moved.layers.insert(gap, added);
    assert_eq!(moved.check_change(&old), Ok(()));

    let mut coated = board(4).stack();
    coated.layers[gap].entry.material = StackMaterial::SolderMask;
    let mut renamed = coated.clone();
    renamed.layers[gap].entry.name = "Mask inside".to_owned();
    renamed.layers[gap - 1].entry.name = "Top".to_owned();
    assert_eq!(renamed.check_change(&coated), Ok(()));
}

/// PV-BOARD-11.3
#[test]
fn a_new_fault_is_found_beside_an_old_one_of_the_same_name() {
    let mut old = board(4).stack();
    let gaps: Vec<_> = (0..old.layers.len())
        .filter(|&i| old.layers[i].entry.material == StackMaterial::Dielectric)
        .collect();
    for &i in &gaps {
        old.layers[i].entry.name = "Prepreg".to_owned();
    }
    old.layers[gaps[0]].entry.thickness = 0;
    let mut new = old.clone();
    new.layers[gaps[2]].entry.thickness = 0;
    let errors = new.check_change(&old).unwrap_err();
    assert_eq!(kinds(&errors), [StackIssueKind::NoThickness]);
    assert_eq!(errors[0].layer, Some(gaps[2]));
}

/// PV-BOARD-11.6
#[cfg(feature = "serde")]
#[test]
fn a_board_with_figures_of_a_newer_version_reads() {
    let mut stack = board(2);
    stack.finish_layers[0] = Some(SurfaceFinish::default());
    stack.stackup[2].properties.density_g_cm3 = Some(1.8);
    stack.build.edge_plating = true;
    let mut json = serde_json::to_value(&stack).unwrap();
    for place in ["/stackup/2/properties", "/finish_layers/0", "/build"] {
        json.pointer_mut(place).unwrap()["roughness_um"] = 1.5.into();
    }
    let read: Board = serde_json::from_value(json).unwrap();
    assert_eq!(read, stack);
}

/// PV-BOARD-11.3
#[test]
fn the_outer_copper_and_the_origins_stay() {
    let old = board(4).stack();
    let copper = old.copper();
    let mut gone = old.clone();
    gone.layers.drain(copper[0]..copper[1]);
    let errors = gone.check_change(&old).unwrap_err();
    assert!(kinds(&errors).contains(&StackIssueKind::OuterMoved));

    let mut twice = old.clone();
    let copy = twice.layers[copper[1] - 1].clone();
    twice.layers.insert(copper[1], copy);
    let errors = twice.check_change(&old).unwrap_err();
    assert_eq!(kinds(&errors), [StackIssueKind::ListedTwice]);
    assert_eq!(errors[0].layer, Some(copper[1]));

    let mut unknown = old.clone();
    unknown.layers[0].was = Some(99);
    let errors = unknown.check_change(&old).unwrap_err();
    assert_eq!(kinds(&errors), [StackIssueKind::UnknownLayer]);

    let mut turned = old.clone();
    turned.layers[copper[1]].entry.material = StackMaterial::Dielectric;
    let errors = turned.check_change(&old).unwrap_err();
    assert_eq!(kinds(&errors), [StackIssueKind::CopperChanged]);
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

/// PV-BOARD-11.5
#[test]
fn via_groups_keep_the_first_example_and_distinguish_coverings() {
    let mut b = board(4);
    let plain = via(Layer::TOP_COPPER, Layer::Copper(1), 0.3);
    let mut filled = plain.clone();
    filled.protection.filled = true;
    let mut open = plain.clone();
    open.mask[0] = ViaMask::Open { diameter: mm(0.65) };
    b.via_spans.push(ViaSpan {
        name: "Laser".into(),
        span: plain.span,
        kind: ViaKind::Micro,
    });
    b.vias = vec![filled, plain.clone(), open, plain];
    let types = b.via_types();
    let groups: Vec<_> = types.iter().map(|t| (t.example, t.count)).collect();
    assert_eq!(groups, [(Some(1), 2), (Some(0), 1), (Some(2), 1)]);
    assert!(types.iter().all(|t| t.kind == ViaKind::Micro));
    assert!(types[1].protection.filled);
    assert_eq!(types[2].tented, [false, true]);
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

/// PV-BOARD-11.2, PV-BOARD-11.3
#[test]
fn a_backplane_has_all_its_layers_and_a_format_can_refuse_them() {
    let tall = Board {
        thickness: mm(6.0),
        copper_layer_count: 40,
        ..Board::default()
    };
    let mut stack = tall.stack();
    assert_eq!(stack.copper().len(), 40);
    assert_eq!(stack.thickness(), mm(6.0));
    assert_eq!(stack.issues(), []);
    let format = StackupSupport {
        most_copper: 32,
        ..StackupSupport::NOTHING
    };
    let errors = format.issues(&stack);
    assert_eq!(kinds(&errors), [StackIssueKind::TooManyCopper]);
    assert_eq!(errors[0].text, "40 copper layers are more than 32");
    assert_eq!(format.issues(&Stackup::standard(32, mm(3.0))), []);

    let core = stack.copper()[1] + 1;
    stack.layers[core].entry.thickness = mm(12.0);
    let thick = stack.issues();
    assert_eq!(thick[0].kind, StackIssueKind::TooThick);
    assert_eq!(thick[0].severity, Severity::Warning);
    assert_eq!(stack.check_change(&tall.stack()), Ok(()));

    let most = Stackup::standard(1000, mm(30.0));
    assert_eq!(most.copper().len(), 256);
    let numbers: std::collections::BTreeSet<_> = most
        .copper()
        .iter()
        .map(|&i| most.layers[i].entry.layer)
        .collect();
    assert_eq!(numbers.len(), 256);
    let mut over = most;
    over.insert(3, StackMaterial::Copper, None);
    assert!(kinds(&over.issues()).contains(&StackIssueKind::TooManyCopper));
}

/// PV-BOARD-11.7
#[test]
fn a_copper_pair_goes_to_the_middle_and_keeps_the_board_as_thick() {
    let mut stack = Stackup::standard(2, 1_600_000);
    for layers in [4, 6, 8] {
        assert!(stack.add_copper_pair());
        assert_eq!(stack.copper().len(), layers);
        assert_eq!(stack.thickness(), 1_600_000);
        assert!(stack.symmetric());
        let kinds: Vec<_> = stack.layers.iter().filter_map(|l| l.entry.kind).collect();
        assert_eq!(kinds.first(), Some(&DielectricKind::Prepreg));
        assert!(kinds.windows(2).all(|k| k[0] != k[1]), "{kinds:?}");
        assert_eq!(stack.issues(), []);
    }
    let mut names: Vec<_> = stack.layers.iter().map(|l| l.entry.name.clone()).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), stack.layers.len());

    let mut single = Stackup::standard(1, 1_600_000);
    assert!(!single.add_copper_pair());
}

/// A board that names its layers, from top to bottom, with a dielectric in each gap.
fn named_board(copper: &[&str], mask: &str, dielectric: &str) -> Stackup {
    let mut stack = board(copper.len()).stack();
    let places = stack.copper();
    for (&i, name) in places.iter().zip(copper) {
        stack.layers[i].entry.name = (*name).to_owned();
    }
    for (n, pair) in places.windows(2).enumerate() {
        stack.layers[pair[0] + 1].entry.name = format!("{dielectric} {}", n + 1);
    }
    stack.layers[places[0] - 1].entry.name = mask.to_owned();
    stack
}

fn names(stack: &Stackup, material: StackMaterial) -> Vec<&str> {
    let all = stack.layers.iter().map(|l| &l.entry);
    let of = all.filter(|e| e.material == material);
    of.map(|e| e.name.as_str()).collect()
}

/// PV-BOARD-11.7
#[test]
fn a_copper_pair_is_named_from_the_top() {
    let mut kicad = named_board(&["F.Cu", "B.Cu"], "F.Mask", "dielectric");
    assert!(kicad.add_copper_pair());
    let copper = StackMaterial::Copper;
    assert_eq!(names(&kicad, copper), ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]);
    assert_eq!(
        names(&kicad, StackMaterial::Dielectric),
        ["dielectric 2", "dielectric 1", "dielectric 3"]
    );

    let mut other = named_board(&["Top Layer", "Bottom Layer"], "Top Solder", "DIELECTRIC");
    assert!(other.add_copper_pair());
    assert_eq!(
        names(&other, copper),
        ["Top Layer", "Inner 1", "Inner 2", "Bottom Layer"]
    );
    assert_eq!(
        names(&other, StackMaterial::Dielectric),
        ["Dielectric 2", "DIELECTRIC 1", "Dielectric 3"]
    );
    assert!(other.add_copper_pair());
    assert_eq!(
        names(&other, copper)[1..5],
        ["Inner 1", "Inner 2", "Inner 3", "Inner 4"]
    );

    let mut usual = Stackup::standard(4, mm(1.6));
    assert!(usual.add_copper_pair());
    let keys: Vec<_> = (1..5).map(|n| Layer::Copper(n).key()).collect();
    assert_eq!(names(&usual, copper)[1..5], keys);
}

/// PV-BOARD-11.4, PV-BOARD-11.7
#[test]
fn names_of_the_user_stay_when_copper_comes_and_goes() {
    let copper = StackMaterial::Copper;
    let old = named_board(&["Top", "GND", "In2.Cu", "Bottom"], "F.Mask", "dielectric");
    let mut stack = old.clone();
    assert!(stack.add_copper_pair());
    assert_eq!(
        names(&stack, copper),
        ["Top", "GND", "In2.Cu", "In3.Cu", "In4.Cu", "Bottom"]
    );
    // The layer that was the second inner one is the fourth now.
    assert_eq!(stack.layers[stack.copper()[4]].was, Some(old.copper()[2]));
    let added = stack.copper()[2];
    stack.layers.drain(added..added + 2);
    stack.renumber();
    assert_eq!(
        names(&stack, copper),
        ["Top", "GND", "In2.Cu", "In3.Cu", "Bottom"]
    );
    let gnd = stack.copper()[1];
    stack.layers.remove(gnd);
    stack.renumber();
    assert_eq!(names(&stack, copper), ["Top", "In1.Cu", "In2.Cu", "Bottom"]);

    // `Inner 2` is a name of the source here, and another spelling of it is the same name.
    let mut taken = named_board(&["Top", "Inner 1", "INNER2", "Bottom"], "Mask", "Core");
    assert!(taken.add_copper_pair());
    assert_eq!(
        names(&taken, copper),
        ["Top", "Inner 1", "Inner 3", "Inner 4", "INNER2", "Bottom"]
    );
}

/// PV-BOARD-11.7
#[test]
fn a_kicad_board_without_a_stack_names_its_new_copper_itself() {
    let info = |layer, name: &str| LayerInfo::new(layer, name);
    let mut board = Board {
        copper_layer_count: 2,
        layers: vec![
            info(Layer::TOP_COPPER, "Top"),
            info(Layer::BOTTOM_COPPER, "Bottom"),
            info(Layer::SolderMask(Side::Top), "F.Mask"),
        ],
        ..Board::default()
    };
    let expected = ["Top", "In1.Cu", "In2.Cu", "Bottom"];
    for coat in ["F.Mask", "F.Silkscreen"] {
        if coat == "F.Silkscreen" {
            board.layers[2] = info(Layer::Silkscreen(Side::Top), coat);
        }
        let mut stack = board.stack();
        assert!(stack.assumed && stack.add_copper_pair());
        assert_eq!(names(&stack, StackMaterial::Copper), expected, "{coat}");
    }
}

/// PV-BOARD-11.4, PV-BOARD-11.7
#[test]
fn added_copper_gets_no_name_that_is_taken() {
    let copper = StackMaterial::Copper;
    let pairs = |names: &[&str], mask: &str, count: usize| {
        let mut stack = named_board(names, mask, "Core");
        for _ in 0..count {
            assert!(stack.add_copper_pair());
        }
        stack
    };
    let other = pairs(&["F.Cu", "In2.Cu", "GND", "B.Cu"], "Mask", 1);
    assert_eq!(
        names(&other, copper),
        ["F.Cu", "In2.Cu", "Inner 2", "In3.Cu", "GND", "B.Cu"]
    );
    // KiCad knows the layer by this name whatever the user calls another one.
    let kicad = pairs(&["F.Cu", "in2.cu", "GND", "B.Cu"], "F.Mask", 1);
    assert_eq!(names(&kicad, copper)[1..4], ["in2.cu", "In2.Cu", "In3.Cu"]);

    let twice = pairs(&["T", "Inner 2", "gnd", "B"], "Mask", 2);
    assert_eq!(
        names(&twice, copper),
        [
            "T", "Inner 2", "Inner 3", "Inner 4", "Inner 5", "Inner 6", "gnd", "B"
        ]
    );
    // Design rules refer to the names in a file, so these stay after it was saved.
    let saved = pairs(&["T", "Inner 1", "Inner 2", "B"], "Mask", 1);
    assert_eq!(
        names(&saved, copper),
        ["T", "Inner 1", "Inner 3", "Inner 4", "Inner 2", "B"]
    );

    // A name given by hand to a layer that has no number yet is not replaced.
    let mut by_hand = named_board(&["T", "B"], "Mask", "Core");
    let at = by_hand.copper()[1];
    let entry = StackEntry {
        name: "Inner 7".to_owned(),
        material: copper,
        ..StackEntry::default()
    };
    by_hand.layers.insert(at, StackLayer { was: None, entry });
    by_hand.renumber();
    by_hand.renumber();
    assert_eq!(names(&by_hand, copper), ["T", "Inner 7", "B"]);
}

/// PV-BOARD-11.2
#[test]
fn an_assumed_stack_has_the_names_of_the_copper_layers() {
    let board = Board {
        copper_layer_count: 4,
        layers: vec![
            LayerInfo::new(Layer::TOP_COPPER, "F.Cu"),
            LayerInfo::new(Layer::Copper(1), "GND"),
            LayerInfo::new(Layer::BOTTOM_COPPER, "B.Cu"),
        ],
        ..Board::default()
    };
    let stack = board.stack();
    assert!(stack.assumed);
    assert_eq!(
        names(&stack, StackMaterial::Copper),
        ["F.Cu", "GND", "inner2_copper", "B.Cu"]
    );
}

/// PV-BOARD-11.7
#[test]
fn a_copper_pair_takes_space_only_from_the_dielectric() {
    for locked in [false, true] {
        let mut stack = Stackup::standard(2, mm(0.6));
        let gap = stack.copper()[0] + 1;
        stack.layers[gap].entry.thickness_locked = locked;
        stack.insert(gap + 1, StackMaterial::Adhesive, None);
        stack.layers[gap + 1].entry.thickness = mm(0.8);
        let before = stack.thickness();
        assert!(stack.add_copper_pair());
        assert_eq!(stack.layers[gap + 3].entry.thickness, mm(0.8));
        assert_eq!(stack.layers[gap + 2].entry.kind, Some(DielectricKind::Core));
        let extra = if locked { mm(0.235) } else { 0 };
        assert_eq!(stack.thickness(), before + extra);
    }
}

/// PV-BOARD-11.3, PV-BOARD-11.7
#[test]
fn extreme_thicknesses_can_be_inspected_and_edited() {
    let mut stack = Stackup::standard(4, Coord::MAX);
    assert!(stack.add_copper_pair());
    assert_eq!(stack.thickness(), Coord::MAX);
    let top = stack.copper()[0];
    stack.layers[top].entry.thickness = Coord::MAX;
    assert_eq!(stack.thickness(), Coord::MAX);
    stack.layers[top].entry.thickness = Coord::MIN;
    assert!(kinds(&stack.issues()).contains(&StackIssueKind::NoThickness));
    assert!(!stack.symmetric());
    assert!(length_text(Coord::MIN, false).ends_with(" mm"));
    assert_eq!(Stackup::standard(2, Coord::MIN), Stackup::standard(2, 0));
}

/// PV-BOARD-11.7
#[test]
fn an_added_layer_is_like_those_of_its_kind() {
    let mut stack = board(4).stack();
    let copper = stack.copper();
    stack.layers[copper[0] + 1].entry.substance = "PP-006".to_owned();
    stack.layers[copper[0] + 1].entry.properties = MaterialProperties {
        construction: Some("7628".to_owned()),
        resin_percent: Some(50.0),
        ..MaterialProperties::default()
    };
    let at = copper[0] + 2;
    stack.insert(at, StackMaterial::Dielectric, Some(DielectricKind::Prepreg));
    let added = &stack.layers[at];
    assert_eq!(added.was, None);
    assert_eq!(added.entry.substance, "PP-006");
    assert_eq!(added.entry.thickness, mm(0.1));
    assert_eq!(added.entry.properties.resin_percent, Some(50.0));
    assert_eq!(added.entry.properties.construction, None);
    assert_eq!(added.entry.name, "Dielectric 4");

    stack.insert(at + 1, StackMaterial::Copper, None);
    assert_eq!(stack.layers[at + 1].entry.layer, Some(Layer::Copper(1)));
    assert_eq!(stack.layers[at + 1].entry.thickness, mm(0.035));

    stack.insert(usize::MAX, StackMaterial::SolderMask, None);
    let mask = &stack.layers.last().unwrap().entry;
    assert_eq!(mask.layer, Some(Layer::SolderMask(Side::Bottom)));
    assert_eq!(mask.thickness, mm(0.01));
}

/// What a simple file format stores.
const FORMAT: StackupSupport = StackupSupport {
    most_copper: 32,
    movable: &[StackMaterial::Copper, StackMaterial::Dielectric],
    copper: &[LayerField::Name, LayerField::Thickness],
    dielectric: &[
        LayerField::Thickness,
        LayerField::Substance,
        LayerField::DielectricConstant,
        LayerField::FrequencyHz,
    ],
    finish: FinishSupport::Name,
    ..StackupSupport::NOTHING
};

/// PV-BOARD-11.8
#[test]
fn only_layers_that_a_format_can_leave_out_can_be_removed() {
    let mut stack = board(4).stack();
    let copper = stack.copper();
    assert_eq!(FORMAT.can_remove(&stack, copper[1]), Ok(()));
    assert_eq!(FORMAT.can_remove(&stack, copper[1] + 1), Ok(()));
    let outer = Err(KeptLayer::OuterCopper);
    assert_eq!(FORMAT.can_remove(&stack, copper[0]), outer);
    assert_eq!(FORMAT.can_remove(&stack, copper[3]), outer);
    assert_eq!(FORMAT.can_remove(&stack, 0), Err(KeptLayer::Coating));
    assert_eq!(FORMAT.can_remove(&stack, 99), Err(KeptLayer::Missing));
    stack.insert(0, StackMaterial::SolderMask, None);
    assert_eq!(FORMAT.can_remove(&stack, 0), Ok(()));
}

/// PV-BOARD-11.8
#[test]
fn what_a_format_leaves_out_is_known_before_and_after() {
    let mut stack = board(2).stack();
    let copper = stack.copper()[0];
    let e = &mut stack.layers[copper + 1].entry;
    e.properties.density_g_cm3 = Some(1.85);
    e.properties.glass_transition_c = Some(170.0);
    e.properties.frequency_hz = Some(1e9);
    e.properties
        .other
        .insert("Grade".to_owned(), "A".to_owned());
    stack.finish[1] = Some(SurfaceFinish {
        name: "ENIG".to_owned(),
        material: "Au".to_owned(),
        ..SurfaceFinish::default()
    });
    stack.plating.hole_wall = Some(mm(0.02));
    stack.build.edge_plating = true;

    let written = FORMAT.trimmed(&stack);
    let e = &written.layers[copper + 1].entry;
    assert_eq!(e.name, "");
    assert_eq!((e.kind, e.loss_tangent), (None, None));
    assert_eq!(e.dielectric_constant, Some(4.5));
    assert_eq!(e.properties.frequency_hz, Some(1e9));
    assert_eq!(written.layers[copper].entry.name, "top_copper");
    let finish = written.finish.each_ref().map(|f| f.as_ref().unwrap());
    assert_eq!(finish[0], finish[1]);
    assert_eq!(
        (finish[0].name.as_str(), finish[0].material.as_str()),
        ("ENIG", "")
    );
    assert!(written.plating.is_unknown());
    assert_eq!(written.build, BuildOptions::default());

    let lost = stack.lost_in(&written);
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].layer, copper + 1);
    let expected = MaterialProperties {
        density_g_cm3: Some(1.85),
        glass_transition_c: Some(170.0),
        other: [("Grade".to_owned(), "A".to_owned())].into(),
        ..MaterialProperties::default()
    };
    assert_eq!(lost[0].properties, expected);
    assert_eq!(written.lost_in(&written), []);
}

/// PV-BOARD-11.6
#[test]
fn material_names_differ_by_letters_and_digits_only() {
    assert!(same_material("RO 4350-B", "ro4350b"));
    assert!(!same_material("FR408", "FR-4"));
    assert!(same_material("Époxy_2", "é POXY-2"));
    // A lowercase mapping may expand to more than one character.
    assert!(same_material("İ-1", "İ1"));
    assert!(!same_material("İ-1", "i1"));
}

/// PV-BOARD-11.9
#[test]
fn every_kind_of_layer_has_words_of_its_own() {
    let words: std::collections::BTreeSet<_> = StackMaterial::KINDS
        .into_iter()
        .map(|(material, kind)| {
            let entry = StackEntry {
                material,
                kind,
                ..StackEntry::default()
            };
            entry.kind_label()
        })
        .collect();
    assert_eq!(words.len(), 10);
}

/// PV-BOARD-11.9
#[test]
fn a_table_has_a_cell_for_every_layer_and_marks_typical_figures() {
    let mut stack = board(4).stack();
    for l in &mut stack.layers {
        l.entry.dielectric_constant = None;
    }
    let options = TableOptions {
        typical: true,
        ..TableOptions::default()
    };
    let columns = table(&stack, &options);
    assert!(columns.iter().all(|c| c.cells.len() == stack.layers.len()));
    let titles: Vec<_> = columns.iter().map(|c| c.title).collect();
    assert_eq!(
        titles[..5],
        ["Type", "Material", "Thickness", "Weight", "Dk"]
    );
    let core = stack.copper()[0] + 1;
    let cell = |title: &str| {
        let column = columns.iter().find(|c| c.title == title).unwrap();
        (column.cells[core].text.as_str(), column.cells[core].typical)
    };
    assert_eq!(cell("Type"), ("Prepreg", false));
    assert_eq!(cell("Dk"), ("4.5", true));
    assert_eq!(cell("Df"), ("0.02", false));
    let tg = columns
        .iter()
        .find(|c| c.title == "Glass transition")
        .unwrap();
    assert_eq!(tg.unit, "°C");
    let own = table(&stack, &TableOptions::default());
    assert!(own.iter().all(|c| c.title != "Dk"));
}

/// PV-BOARD-11.9
#[test]
fn the_board_and_its_vias_are_described_in_lines() {
    let mut b = board(4);
    b.vias = vec![via(Layer::TOP_COPPER, Layer::Copper(1), 0.3)];
    let stack = b.stack();
    assert_eq!(summary(&stack, false), ["1.6 mm thick, 4 copper layers"]);
    assert_eq!(
        via_notes(&stack, &b.via_types()[0], false)[..4],
        ["Blind", "L1 to L2", "Hole 300 µm", "Pad 600 µm"]
    );
    assert_eq!(length_text(mm(0.3), true), "11.811 mil");
    assert_eq!(length_text(mm(1.0), false), "1 mm");
}

/// PV-JSON-1.7
#[cfg(feature = "serde")]
#[test]
fn the_kinds_of_issues_have_the_names_of_the_serde_form() {
    for kind in [
        StackIssueKind::NoThickness,
        StackIssueKind::TooThick,
        StackIssueKind::Permittivity,
        StackIssueKind::LossTangent,
        StackIssueKind::NotANumber,
        StackIssueKind::CoatingInside,
        StackIssueKind::NotInsulated,
        StackIssueKind::NoCopper,
        StackIssueKind::TooManyCopper,
        StackIssueKind::OddCopper,
        StackIssueKind::NotSymmetric,
        StackIssueKind::UnknownLayer,
        StackIssueKind::ListedTwice,
        StackIssueKind::CopperChanged,
        StackIssueKind::OuterMoved,
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
    }
}
