//! A stack-up with every kind of via, for the side view.

use ecad_model::board::{Board, Plating, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Color, Point, mm};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{
    BuildOptions, DielectricKind, EdgeConnector, MaterialProperties, SurfaceFinish,
};

fn row(material: StackMaterial, layer: Option<Layer>, thickness: f64, name: &str) -> StackEntry {
    StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        name: name.to_owned(),
        ..StackEntry::default()
    }
}

fn dielectric(kind: DielectricKind, thickness: f64, substance: &str, glass: &str) -> StackEntry {
    StackEntry {
        kind: Some(kind),
        substance: substance.to_owned(),
        dielectric_constant: Some(if substance == "RO4350B" { 3.66 } else { 4.1 }),
        properties: MaterialProperties {
            construction: (!glass.is_empty()).then(|| glass.to_owned()),
            ..MaterialProperties::default()
        },
        ..row(StackMaterial::Dielectric, None, thickness, "")
    }
}

fn via(from: Layer, to: Layer, drill: f64, pad: f64, tented: bool, closed: [bool; 3]) -> Via {
    let [filled, capped, plugged] = closed;
    Via {
        drill: mm(drill),
        diameter: mm(pad),
        span: LayerSpan { from, to },
        mask: [if tented {
            ViaMask::Covered
        } else {
            ViaMask::Open { diameter: mm(pad) }
        }; 2],
        protection: ViaProtection {
            filled,
            capped,
            plugged: [plugged, false],
            ..ViaProtection::default()
        },
        position: Point::ZERO,
        net: None,
        layer_diameters: Vec::new(),
        component: None,
        id: None,
    }
}

/// An eight-layer board with a low-loss outer core, micro, blind, buried and through vias.
#[must_use]
pub fn hdi_board() -> Board {
    use DielectricKind::{Core, Prepreg};
    let copper = |layer, t, name| row(StackMaterial::Copper, Some(layer), t, name);
    let mask = |side, name| StackEntry {
        color: Some(Color::rgb(0x1b, 0x5e, 0xa8)),
        dielectric_constant: Some(3.5),
        ..row(
            StackMaterial::SolderMask,
            Some(Layer::SolderMask(side)),
            0.02,
            name,
        )
    };
    let ink = |side, name| {
        row(
            StackMaterial::Silkscreen,
            Some(Layer::Silkscreen(side)),
            0.0,
            name,
        )
    };
    let mut stackup = vec![
        ink(Side::Top, "Top silkscreen"),
        mask(Side::Top, "Top solder mask"),
        copper(Layer::TOP_COPPER, 0.035, "Top"),
        dielectric(Prepreg, 0.08, "370HR", "1080"),
        copper(Layer::Copper(1), 0.0175, "Ground 1"),
        dielectric(Core, 0.254, "RO4350B", ""),
        copper(Layer::Copper(2), 0.0175, "Signal 1"),
        dielectric(Prepreg, 0.2, "370HR", "2-2116"),
        copper(Layer::Copper(3), 0.035, "Power 1"),
        dielectric(Core, 0.36, "370HR", "2-7628"),
        copper(Layer::Copper(4), 0.035, "Power 2"),
        dielectric(Prepreg, 0.2, "370HR", "2-2116"),
        copper(Layer::Copper(5), 0.0175, "Signal 2"),
        dielectric(Core, 0.254, "RO4350B", ""),
        copper(Layer::Copper(6), 0.0175, "Ground 2"),
        dielectric(Prepreg, 0.08, "370HR", "1080"),
        copper(Layer::BOTTOM_COPPER, 0.035, "Bottom"),
        mask(Side::Bottom, "Bottom solder mask"),
        ink(Side::Bottom, "Bottom silkscreen"),
    ];
    for (n, gap) in stackup
        .iter_mut()
        .filter(|e| e.material == StackMaterial::Dielectric)
        .enumerate()
    {
        gap.name = format!("Dielectric {}", n + 1);
    }
    let finish = SurfaceFinish {
        name: "ENIG".to_owned(),
        thickness: Some(mm(0.004)),
        ..SurfaceFinish::default()
    };
    let (top, bottom) = (Layer::TOP_COPPER, Layer::BOTTOM_COPPER);
    let (open, closed) = ([false; 3], [true, true, false]);
    let mut vias = vec![via(top, bottom, 0.3, 0.6, true, open); 214];
    vias.extend(vec![via(top, bottom, 0.4, 0.8, false, closed); 36]);
    vias.extend(vec![
        via(top, Layer::Copper(1), 0.1, 0.25, false, closed);
        122
    ]);
    vias.extend(vec![
        via(Layer::Copper(6), bottom, 0.1, 0.25, true, open);
        87
    ]);
    vias.extend(vec![
        via(
            top,
            Layer::Copper(3),
            0.2,
            0.45,
            true,
            [false, false, true]
        );
        12
    ]);
    vias.extend(vec![
        via(
            Layer::Copper(1),
            Layer::Copper(6),
            0.2,
            0.45,
            true,
            [true, false, false]
        );
        64
    ]);
    Board {
        thickness: stackup.iter().map(|e| e.thickness).sum(),
        stackup,
        copper_layer_count: 8,
        finish: Some(finish.name.clone()),
        finish_layers: [Some(finish.clone()), Some(finish)],
        plating: Plating {
            hole_wall: Some(mm(0.025)),
            ..Plating::default()
        },
        build: BuildOptions {
            impedance_controlled: true,
            edge_connector: EdgeConnector::Bevelled,
            edge_plating: true,
        },
        vias,
        ..Board::default()
    }
}
