//! Guards what `DrawingView` draws and reports. Each scenario's tessellated output is
//! digested; a refactor of the view must leave every digest and every event unchanged.
//! Run with `PRINT_DIGESTS=1 cargo test -p ecad-egui --test view_output -- --nocapture` to
//! print the table after an intended rendering change.

mod fixture;

use std::collections::BTreeSet;

use ecad_draw::{Drawing, Owner};
use ecad_egui::{DrawingView, Highlight, Overlay, OverlayKind};
use ecad_model::layer::Side;
use fixture::{Harness, arc, digest};

#[derive(Default)]
struct Run {
    lines: Vec<String>,
}

impl Run {
    fn step(
        &mut self,
        name: &str,
        h: &mut Harness,
        view: &mut DrawingView,
        highlight: &Highlight,
        overlays: &[Overlay],
    ) {
        let mut ev = None;
        let prims = h.frame(|ui| ev = Some(view.show(ui, highlight, overlays)));
        let ev = ev.unwrap();
        let pointer = ev.pointer.map(|p| format!("[{:.3},{:.3}]", p[0], p[1]));
        self.lines.push(format!(
            "{name}: {:016x} hovered={:?} pointer={pointer:?} clicked={:?}",
            digest(&prims),
            ev.hovered,
            ev.clicked
        ));
    }
}

fn scenarios(drawing: Drawing) -> Vec<String> {
    let mut h = Harness::new();
    let mut view = DrawingView::new(arc(drawing));
    let none = Highlight::default();
    let mut r = Run::default();
    // Fonts install on the first frame and take effect from the next.
    for i in 0..3 {
        r.step(&format!("idle{i}"), &mut h, &mut view, &none, &[]);
    }
    h.hover(400.0, 300.0);
    r.step("hover-centre", &mut h, &mut view, &none, &[]);
    r.step("hover-still", &mut h, &mut view, &none, &[]);
    h.hover(250.0, 220.0);
    r.step("hover-moved", &mut h, &mut view, &none, &[]);
    // Sweep the pointer over the view: picking must report the same owners everywhere.
    let mut picks = Vec::new();
    for y in (40..600).step_by(37) {
        for x in (30..800).step_by(41) {
            h.hover(x as f32, y as f32);
            let mut ev = None;
            h.frame(|ui| ev = Some(view.show(ui, &none, &[])));
            picks.push(format!("{:?}", ev.unwrap().hovered));
        }
    }
    r.lines.push(format!("sweep: {}", picks.join(" ")));
    h.click(400.0, 300.0);
    r.step("click", &mut h, &mut view, &none, &[]);
    let owners: Vec<Owner> = view
        .owner_bounds()
        .keys()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let selected = Highlight {
        selected: owners.iter().copied().take(3).collect(),
        net: None,
        dim_others: true,
    };
    r.step("selected-dim", &mut h, &mut view, &selected, &[]);
    let net = Highlight {
        selected: BTreeSet::new(),
        net: Some(1),
        dim_others: false,
    };
    r.step("net", &mut h, &mut view, &net, &[]);
    let first = view.drawing().layers.first().map(|l| l.key.clone());
    view.active_layer = view
        .drawing()
        .layers
        .iter()
        .find(|l| l.key.contains("copper"))
        .map(|l| l.key.clone())
        .or(first);
    r.step("active-layer", &mut h, &mut view, &none, &[]);
    view.active_layer = None;
    let overlays = [
        Overlay {
            kind: OverlayKind::Point([10.0, 10.0]),
            color: egui::Color32::RED,
            label: Some("1".into()),
            active: true,
        },
        Overlay {
            kind: OverlayKind::Zone(ecad_draw::Bounds {
                min: [5.0, 5.0],
                max: [25.0, 15.0],
            }),
            color: egui::Color32::YELLOW,
            label: Some("12".into()),
            active: false,
        },
    ];
    r.step("overlays", &mut h, &mut view, &none, &overlays);
    view.set_zoom_factor(0.2);
    r.step("zoomed-out", &mut h, &mut view, &none, &[]);
    view.set_zoom_factor(8.0);
    r.step("zoomed-in", &mut h, &mut view, &none, &[]);
    view.set_zoom_factor(1.0);
    let hidden: Vec<String> = view
        .drawing()
        .layers
        .iter()
        .step_by(2)
        .map(|l| l.key.clone())
        .collect();
    for k in hidden {
        view.visible.insert(k, false);
    }
    r.step("half-hidden", &mut h, &mut view, &none, &[]);
    r.lines
}

fn check(name: &str, lines: &[String], want: &str) {
    let got = lines.join("\n");
    if std::env::var_os("PRINT_DIGESTS").is_some() {
        println!("--- {name}\n{got}");
        return;
    }
    assert_eq!(got.trim(), want.trim(), "{name} output changed");
}

#[test]
fn board_from_above_draws_the_same() {
    check(
        "board top",
        &scenarios(fixture::board_view_drawing(Side::Top)),
        BOARD_TOP,
    );
}

#[test]
fn board_from_below_draws_the_same() {
    check(
        "board bottom",
        &scenarios(fixture::board_view_drawing(Side::Bottom)),
        BOARD_BOTTOM,
    );
}

#[test]
fn kicad_sheet_draws_the_same() {
    check(
        "kicad sheet",
        &scenarios(fixture::kicad_sheet()),
        KICAD_SHEET,
    );
}

#[test]
fn altium_sheet_draws_the_same() {
    check(
        "altium sheet",
        &scenarios(fixture::altium_sheet()),
        ALTIUM_SHEET,
    );
}

const BOARD_TOP: &str = r#"
idle0: 27a9744deb09b566 hovered=None pointer=None clicked=None
idle1: 093d0940f2da0afe hovered=None pointer=None clicked=None
idle2: 093d0940f2da0afe hovered=None pointer=None clicked=None
hover-centre: 093d0940f2da0afe hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-still: 093d0940f2da0afe hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-moved: 1483ce14584e2654 hovered=Some(Component(63)) pointer=Some("[22.043,30.511]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pad(168)) Some(Via(28)) Some(Pad(171)) Some(Component(86)) Some(Pad(174)) Some(Via(29)) Some(Pad(177)) Some(Pad(178)) Some(Track(89)) Some(Track(90)) Some(Pad(183)) Some(Pad(184)) Some(Track(92)) Some(Pad(187)) Some(Component(94)) Some(Pad(190)) Some(Track(95)) None None Some(Pad(144)) None None Some(Component(74)) Some(Component(75)) None Some(Component(76)) Some(Pad(154)) None None Some(Component(79)) Some(Pad(160)) None None Some(Component(82)) Some(Component(83)) None None None Some(Component(60)) None None Some(Component(62)) Some(Component(63)) None Some(Component(64)) Some(Component(65)) None None Some(Component(67)) Some(Component(68)) None None Some(Component(70)) Some(Component(71)) None None None Some(Component(60)) None None Some(Component(62)) None None Some(Component(64)) Some(Component(65)) None None Some(Component(67)) Some(Component(68)) None None Some(Component(70)) None None None None Some(Pad(96)) None None Some(Component(50)) Some(Pad(102)) None Some(Pad(105)) Some(Pad(106)) None None Some(Component(55)) Some(Pad(112)) None None Some(Component(58)) Some(Pad(118)) None None None Some(Pad(72)) Some(Via(12)) Some(Pad(75)) Some(Component(38)) Some(Pad(78)) Some(Via(13)) Some(Pad(81)) Some(Pad(82)) Some(Track(41)) Some(Track(42)) Some(Pad(87)) Some(Pad(88)) Some(Track(44)) Some(Pad(91)) Some(Component(46)) Some(Pad(94)) Some(Track(47)) None None Some(Component(24)) None None Some(Component(26)) Some(Component(27)) None Some(Component(28)) Some(Component(29)) None None Some(Component(31)) Some(Component(32)) None None Some(Component(34)) Some(Component(35)) None None None Some(Component(12)) None None Some(Component(14)) Some(Component(15)) None Some(Component(16)) Some(Component(17)) None None Some(Component(19)) Some(Component(20)) None None Some(Component(22)) Some(Component(23)) None None None Some(Component(12)) None None Some(Component(14)) None None Some(Component(16)) Some(Component(17)) None None Some(Component(19)) Some(Component(20)) None None Some(Component(22)) None None None None Some(Pad(0)) None None Some(Component(2)) Some(Pad(6)) Some(Via(1)) Some(Pad(9)) Some(Pad(10)) None None Some(Pad(15)) Some(Pad(16)) None Some(Pad(19)) Some(Component(10)) Some(Pad(22)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 093d0940f2da0afe hovered=None pointer=Some("[38.000,22.000]") clicked=Some([])
selected-dim: 62aefa87268a3b96 hovered=None pointer=Some("[38.000,22.000]") clicked=None
net: 2f6fc0fbcd9e1477 hovered=None pointer=Some("[38.000,22.000]") clicked=None
active-layer: c73dd58b2abd1a4b hovered=None pointer=Some("[38.000,22.000]") clicked=None
overlays: 43f0c2047ffef9b4 hovered=None pointer=Some("[38.000,22.000]") clicked=None
zoomed-out: 45f4fc1acebbbf3a hovered=Some(Pad(108)) pointer=Some("[38.000,22.000]") clicked=None
zoomed-in: cdf801801fd7b52b hovered=None pointer=Some("[38.000,22.000]") clicked=None
half-hidden: 50d86abe300350da hovered=None pointer=Some("[38.000,22.000]") clicked=None
"#;
const BOARD_BOTTOM: &str = r#"
idle0: c1e1e6753363bbf3 hovered=None pointer=None clicked=None
idle1: 1871b4a75e99715b hovered=None pointer=None clicked=None
idle2: 1871b4a75e99715b hovered=None pointer=None clicked=None
hover-centre: 1871b4a75e99715b hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-still: 1871b4a75e99715b hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-moved: 1871b4a75e99715b hovered=None pointer=Some("[53.957,30.511]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Track(95)) Some(Pad(190)) Some(Pad(189)) Some(Track(93)) Some(Track(92)) Some(Pad(184)) Some(Pad(183)) Some(Via(30)) Some(Track(89)) Some(Pad(178)) Some(Pad(177)) Some(Via(29)) Some(Pad(174)) Some(Pad(173)) Some(Track(85)) Some(Via(28)) Some(Pad(168)) None None None Some(Pad(166)) Some(Component(82)) None None Some(Pad(160)) Some(Component(79)) None None Some(Component(77)) Some(Component(76)) None Some(Pad(150)) Some(Component(74)) None None Some(Pad(144)) None None None Some(Component(71)) Some(Component(70)) None None Some(Component(68)) Some(Component(67)) None None Some(Component(65)) Some(Component(64)) None Some(Component(63)) Some(Component(62)) None None Some(Component(60)) None None None None Some(Component(70)) None None Some(Component(68)) Some(Component(67)) None None Some(Component(65)) None None None Some(Component(62)) None None Some(Component(60)) None None None Some(Pad(118)) Some(Component(58)) None None Some(Pad(112)) Some(Pad(111)) None None Some(Component(53)) None None Some(Pad(102)) Some(Component(50)) None None Some(Pad(96)) None None Some(Track(47)) Some(Pad(94)) Some(Pad(93)) Some(Track(45)) Some(Track(44)) Some(Pad(88)) Some(Pad(87)) Some(Via(14)) Some(Track(41)) Some(Pad(82)) Some(Pad(81)) Some(Via(13)) Some(Pad(78)) Some(Pad(77)) Some(Track(37)) Some(Via(12)) Some(Pad(72)) None None None Some(Component(35)) Some(Component(34)) None None Some(Component(32)) Some(Component(31)) None None Some(Component(29)) Some(Component(28)) None Some(Component(27)) Some(Component(26)) None None Some(Component(24)) None None None Some(Component(23)) Some(Component(22)) None None Some(Component(20)) Some(Component(19)) None None Some(Component(17)) Some(Component(16)) None Some(Component(15)) Some(Component(14)) None None Some(Component(12)) None None None None Some(Component(22)) None None Some(Component(20)) Some(Component(19)) None None Some(Component(17)) None None None Some(Component(14)) None None Some(Component(12)) None None None Some(Pad(22)) Some(Component(10)) None None Some(Pad(16)) Some(Pad(15)) None None Some(Pad(10)) Some(Pad(9)) Some(Via(1)) Some(Pad(6)) Some(Pad(5)) None None Some(Pad(0)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 1871b4a75e99715b hovered=None pointer=Some("[38.000,22.000]") clicked=Some([])
selected-dim: 26685c69917adde4 hovered=None pointer=Some("[38.000,22.000]") clicked=None
net: bf24595a6893f5b2 hovered=None pointer=Some("[38.000,22.000]") clicked=None
active-layer: 3addd13c9b5542e0 hovered=None pointer=Some("[38.000,22.000]") clicked=None
overlays: f1e7beff62e594e1 hovered=None pointer=Some("[38.000,22.000]") clicked=None
zoomed-out: acacf338f0d69ed0 hovered=Some(Pad(108)) pointer=Some("[38.000,22.000]") clicked=None
zoomed-in: f802f34a08a460ce hovered=None pointer=Some("[38.000,22.000]") clicked=None
half-hidden: d41adcd6f997b416 hovered=None pointer=Some("[38.000,22.000]") clicked=None
"#;
const KICAD_SHEET: &str = r#"
idle0: 16d981f9bd66c598 hovered=None pointer=None clicked=None
idle1: 16d981f9bd66c598 hovered=None pointer=None clicked=None
idle2: 16d981f9bd66c598 hovered=None pointer=None clicked=None
hover-centre: 16d981f9bd66c598 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-still: 16d981f9bd66c598 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-moved: 16d981f9bd66c598 hovered=None pointer=Some("[89.258,136.596]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 24, pin: 0 }) None Some(Pin { symbol: 25, pin: 0 }) None Some(Wire(26)) None None Some(Pin { symbol: 27, pin: 0 }) None Some(Wire(28)) None None Some(Pin { symbol: 29, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 18, pin: 0 }) None Some(Pin { symbol: 19, pin: 0 }) None Some(Wire(20)) None None Some(Pin { symbol: 21, pin: 0 }) None Some(Wire(22)) None None Some(Pin { symbol: 23, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 12, pin: 0 }) None Some(Pin { symbol: 13, pin: 0 }) None Some(Wire(14)) None None Some(Pin { symbol: 15, pin: 0 }) None Some(Wire(16)) None None Some(Pin { symbol: 17, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 6, pin: 0 }) None Some(Pin { symbol: 7, pin: 0 }) None Some(Wire(8)) None None Some(Pin { symbol: 9, pin: 0 }) None Some(Wire(10)) None None Some(Pin { symbol: 11, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 0, pin: 0 }) None Some(Pin { symbol: 1, pin: 0 }) None Some(Wire(2)) None None Some(Pin { symbol: 3, pin: 0 }) None Some(Wire(4)) None None Some(Pin { symbol: 5, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 16d981f9bd66c598 hovered=None pointer=Some("[148.500,105.000]") clicked=Some([])
selected-dim: fbac7d9716fe4dab hovered=None pointer=Some("[148.500,105.000]") clicked=None
net: 16d981f9bd66c598 hovered=None pointer=Some("[148.500,105.000]") clicked=None
active-layer: 16d981f9bd66c598 hovered=None pointer=Some("[148.500,105.000]") clicked=None
overlays: 83b80e245e713c17 hovered=None pointer=Some("[148.500,105.000]") clicked=None
zoomed-out: e86bf367308cca15 hovered=Some(Pin { symbol: 15, pin: 3 }) pointer=Some("[148.500,105.000]") clicked=None
zoomed-in: f1bee4a2280fe362 hovered=None pointer=Some("[148.500,105.000]") clicked=None
half-hidden: b32355ad0d51dd6f hovered=None pointer=Some("[148.500,105.000]") clicked=None
"#;
const ALTIUM_SHEET: &str = r#"
idle0: 18b0b3e5448610a3 hovered=None pointer=None clicked=None
idle1: c7066ac670cd38ff hovered=None pointer=None clicked=None
idle2: c7066ac670cd38ff hovered=None pointer=None clicked=None
hover-centre: c7066ac670cd38ff hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-still: c7066ac670cd38ff hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-moved: c7066ac670cd38ff hovered=None pointer=Some("[89.258,136.596]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 24, pin: 0 }) None Some(Wire(25)) None Some(Wire(26)) None None Some(Pin { symbol: 27, pin: 0 }) None Some(Wire(28)) None None Some(Pin { symbol: 29, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 18, pin: 0 }) None Some(Wire(19)) None Some(Wire(20)) None None Some(Pin { symbol: 21, pin: 0 }) None Some(Wire(22)) None None Some(Pin { symbol: 23, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 12, pin: 0 }) None Some(Wire(13)) None Some(Wire(14)) None None Some(Pin { symbol: 15, pin: 0 }) None Some(Wire(16)) None None Some(Pin { symbol: 17, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 6, pin: 0 }) None None None Some(Wire(8)) None None Some(Pin { symbol: 9, pin: 0 }) None Some(Wire(10)) None None Some(Pin { symbol: 11, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 0, pin: 0 }) None None None Some(Wire(2)) None None Some(Pin { symbol: 3, pin: 0 }) None Some(Wire(4)) None None Some(Pin { symbol: 5, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: c7066ac670cd38ff hovered=None pointer=Some("[148.500,105.000]") clicked=Some([])
selected-dim: c6fbc7657c4498e8 hovered=None pointer=Some("[148.500,105.000]") clicked=None
net: c7066ac670cd38ff hovered=None pointer=Some("[148.500,105.000]") clicked=None
active-layer: c7066ac670cd38ff hovered=None pointer=Some("[148.500,105.000]") clicked=None
overlays: 25e32116aff7376e hovered=None pointer=Some("[148.500,105.000]") clicked=None
zoomed-out: 701a529b67ac95c3 hovered=Some(Pin { symbol: 15, pin: 3 }) pointer=Some("[148.500,105.000]") clicked=None
zoomed-in: a517353eb457c4cc hovered=None pointer=Some("[148.500,105.000]") clicked=None
half-hidden: 5ef2c79886e3a427 hovered=None pointer=Some("[148.500,105.000]") clicked=None
"#;
