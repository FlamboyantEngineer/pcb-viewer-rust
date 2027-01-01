//! Guards what `DrawingView` draws and reports. Each scenario's tessellated output is
//! digested; a refactor of the view must leave every digest and every event unchanged.
//! Run with `PRINT_DIGESTS=1 python3 scripts/clean-build.py test --locked -p ecad-egui --features liberation-fonts --test view_output -- --nocapture` to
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
        nets: BTreeSet::new(),
        dim_others: true,
    };
    r.step("selected-dim", &mut h, &mut view, &selected, &[]);
    let net = Highlight {
        selected: BTreeSet::new(),
        nets: BTreeSet::from([1]),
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
idle0: 15feb4d7cd318d04 hovered=None pointer=None clicked=None
idle1: 8fe7f75daf96fe14 hovered=None pointer=None clicked=None
idle2: 8fe7f75daf96fe14 hovered=None pointer=None clicked=None
hover-centre: 8fe7f75daf96fe14 hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-still: 8fe7f75daf96fe14 hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-moved: ac43ea55af4b1c18 hovered=Some(Component(75)) pointer=Some("[22.043,30.511]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pad(168)) Some(Via(28)) Some(Track(85)) Some(Component(86)) Some(Track(86)) Some(Via(29)) Some(Pad(177)) Some(Component(89)) Some(Track(89)) Some(Track(90)) Some(Pad(183)) Some(Pad(184)) Some(Track(92)) Some(Track(93)) Some(Component(94)) Some(Track(94)) Some(Track(95)) None None Some(Component(72)) None None Some(Component(74)) Some(Component(75)) None None Some(Component(77)) None None Some(Component(79)) Some(Component(80)) None None Some(Component(82)) Some(Component(83)) None None None None None None Some(Component(62)) Some(Component(63)) None Some(Component(64)) None None None Some(Component(67)) Some(Component(68)) None None None Some(Component(71)) None None None None None None Some(Component(62)) None None None None None None Some(Component(67)) Some(Component(68)) None None None None None None None Some(Component(48)) None None Some(Component(50)) None None None Some(Component(53)) None None Some(Component(55)) Some(Component(56)) None None Some(Component(58)) None None None None Some(Pad(72)) Some(Via(12)) Some(Track(37)) None Some(Track(38)) Some(Via(13)) Some(Pad(81)) Some(Component(41)) Some(Track(41)) Some(Track(42)) Some(Pad(87)) Some(Pad(88)) Some(Track(44)) Some(Track(45)) Some(Component(46)) Some(Track(46)) Some(Track(47)) None None Some(Component(24)) None None Some(Component(26)) None None Some(Component(28)) Some(Component(29)) None None Some(Component(31)) None None None Some(Component(34)) Some(Component(35)) None None None Some(Component(12)) None None Some(Component(14)) Some(Component(15)) None None Some(Component(17)) None None Some(Component(19)) Some(Component(20)) None None Some(Component(22)) Some(Component(23)) None None None Some(Component(12)) None None Some(Component(14)) None None None Some(Component(17)) None None Some(Component(19)) Some(Component(20)) None None Some(Component(22)) None None None None Some(Pad(0)) None None Some(Component(2)) None Some(Via(1)) Some(Component(4)) None None None Some(Component(7)) Some(Pad(16)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 8fe7f75daf96fe14 hovered=None pointer=Some("[38.000,22.000]") clicked=Some([])
selected-dim: 6bd007f01b6179dc hovered=None pointer=Some("[38.000,22.000]") clicked=None
net: dab870e54c834d24 hovered=None pointer=Some("[38.000,22.000]") clicked=None
active-layer: f5d2d21a2fda5d66 hovered=None pointer=Some("[38.000,22.000]") clicked=None
overlays: 92468134c633e0a1 hovered=None pointer=Some("[38.000,22.000]") clicked=None
zoomed-out: 294d741884be8d67 hovered=Some(Track(53)) pointer=Some("[38.000,22.000]") clicked=None
zoomed-in: 4a923c22fab2e723 hovered=None pointer=Some("[38.000,22.000]") clicked=None
half-hidden: 04a73f870df6a4fe hovered=None pointer=Some("[38.000,22.000]") clicked=None
"#;
const BOARD_BOTTOM: &str = r#"
idle0: a85dbd64d806cdbf hovered=None pointer=None clicked=None
idle1: 7e052c52223981e3 hovered=None pointer=None clicked=None
idle2: 7e052c52223981e3 hovered=None pointer=None clicked=None
hover-centre: 7e052c52223981e3 hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-still: 7e052c52223981e3 hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-moved: 7e052c52223981e3 hovered=None pointer=Some("[53.957,30.511]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Track(95)) Some(Track(94)) None Some(Track(93)) Some(Track(92)) Some(Pad(184)) Some(Track(91)) Some(Via(30)) Some(Track(89)) None Some(Track(88)) Some(Via(29)) Some(Pad(174)) None Some(Track(85)) Some(Via(28)) None None None None None None None None None None None None None Some(Component(76)) None None None None None None None None None None Some(Component(70)) None None None None None None Some(Component(65)) None None None None None None Some(Component(60)) None None None None Some(Component(70)) None None None None None None Some(Component(65)) None None None None None None Some(Component(60)) None None None None None None None None None None None None None None None None None None None None None Some(Track(47)) Some(Track(46)) None Some(Track(45)) Some(Track(44)) Some(Track(43)) Some(Pad(87)) Some(Via(14)) Some(Track(41)) None Some(Track(40)) Some(Via(13)) Some(Track(38)) Some(Component(38)) Some(Track(37)) Some(Via(12)) None None None None None None None None Some(Component(32)) None None None None None None Some(Component(27)) None None None None None None None None None None None None None None None None Some(Component(16)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Component(10)) None None None None None None Some(Component(5)) None Some(Via(1)) None None None None Some(Pad(0)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 7e052c52223981e3 hovered=None pointer=Some("[38.000,22.000]") clicked=Some([])
selected-dim: ea13b680dc597a18 hovered=None pointer=Some("[38.000,22.000]") clicked=None
net: 93c8685b5dd5b650 hovered=None pointer=Some("[38.000,22.000]") clicked=None
active-layer: 60505cc9636f0732 hovered=None pointer=Some("[38.000,22.000]") clicked=None
overlays: 4d26bfddd476a266 hovered=None pointer=Some("[38.000,22.000]") clicked=None
zoomed-out: e12a8112f1ac0bd8 hovered=Some(Track(53)) pointer=Some("[38.000,22.000]") clicked=None
zoomed-in: 92ffc3cb54eeb779 hovered=None pointer=Some("[38.000,22.000]") clicked=None
half-hidden: 707652497adc7880 hovered=None pointer=Some("[38.000,22.000]") clicked=None
"#;
const KICAD_SHEET: &str = r#"
idle0: 3362d9d0d9e46fd1 hovered=None pointer=None clicked=None
idle1: 3362d9d0d9e46fd1 hovered=None pointer=None clicked=None
idle2: 3362d9d0d9e46fd1 hovered=None pointer=None clicked=None
hover-centre: 3362d9d0d9e46fd1 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-still: 3362d9d0d9e46fd1 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-moved: 3362d9d0d9e46fd1 hovered=None pointer=Some("[89.258,136.596]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 24, pin: 0 }) None Some(Pin { symbol: 25, pin: 0 }) None Some(Wire(26)) None None Some(Pin { symbol: 27, pin: 0 }) None Some(Wire(28)) None None Some(Pin { symbol: 29, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 18, pin: 0 }) None Some(Pin { symbol: 19, pin: 0 }) None Some(Wire(20)) None None Some(Pin { symbol: 21, pin: 0 }) None Some(Wire(22)) None None Some(Pin { symbol: 23, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 12, pin: 0 }) None Some(Pin { symbol: 13, pin: 0 }) None Some(Wire(14)) None None Some(Pin { symbol: 15, pin: 0 }) None Some(Wire(16)) None None Some(Pin { symbol: 17, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 6, pin: 0 }) None Some(Pin { symbol: 7, pin: 0 }) None Some(Wire(8)) None None Some(Pin { symbol: 9, pin: 0 }) None Some(Wire(10)) None None Some(Pin { symbol: 11, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 0, pin: 0 }) None Some(Pin { symbol: 1, pin: 0 }) None Some(Wire(2)) None None Some(Pin { symbol: 3, pin: 0 }) None Some(Wire(4)) None None Some(Pin { symbol: 5, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 3362d9d0d9e46fd1 hovered=None pointer=Some("[148.500,105.000]") clicked=Some([])
selected-dim: 53eaa0a355c6411d hovered=None pointer=Some("[148.500,105.000]") clicked=None
net: 3362d9d0d9e46fd1 hovered=None pointer=Some("[148.500,105.000]") clicked=None
active-layer: 3362d9d0d9e46fd1 hovered=None pointer=Some("[148.500,105.000]") clicked=None
overlays: d0aad02b5f61832f hovered=None pointer=Some("[148.500,105.000]") clicked=None
zoomed-out: da9a12c8d4a4c081 hovered=Some(Pin { symbol: 15, pin: 3 }) pointer=Some("[148.500,105.000]") clicked=None
zoomed-in: 7d54ac1169ecf715 hovered=None pointer=Some("[148.500,105.000]") clicked=None
half-hidden: b32355ad0d51dd6f hovered=None pointer=Some("[148.500,105.000]") clicked=None
"#;
const ALTIUM_SHEET: &str = r#"
idle0: c7f74899cbaaa6ad hovered=None pointer=None clicked=None
idle1: 1ff33c8142eb8875 hovered=None pointer=None clicked=None
idle2: 1ff33c8142eb8875 hovered=None pointer=None clicked=None
hover-centre: 1ff33c8142eb8875 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-still: 1ff33c8142eb8875 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-moved: 1ff33c8142eb8875 hovered=None pointer=Some("[89.258,136.596]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 24, pin: 0 }) None Some(Wire(25)) None Some(Wire(26)) Some(Pin { symbol: 26, pin: 0 }) None Some(Wire(27)) None Some(Wire(28)) Some(Pin { symbol: 28, pin: 0 }) None Some(Pin { symbol: 29, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 18, pin: 0 }) None Some(Wire(19)) None Some(Wire(20)) Some(Pin { symbol: 20, pin: 0 }) None Some(Wire(21)) None Some(Wire(22)) Some(Pin { symbol: 22, pin: 0 }) None Some(Pin { symbol: 23, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 12, pin: 1 }) None Some(Wire(13)) None Some(Wire(14)) Some(Pin { symbol: 14, pin: 0 }) None Some(Wire(15)) None Some(Wire(16)) Some(Pin { symbol: 16, pin: 0 }) None Some(Pin { symbol: 17, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 6, pin: 1 }) None None None Some(Wire(8)) Some(Pin { symbol: 8, pin: 0 }) None None None Some(Wire(10)) Some(Pin { symbol: 10, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 0, pin: 1 }) None None None Some(Wire(2)) None None None None Some(Wire(4)) None None Some(Pin { symbol: 5, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 1ff33c8142eb8875 hovered=None pointer=Some("[148.500,105.000]") clicked=Some([])
selected-dim: 1186e4b0cee441fa hovered=None pointer=Some("[148.500,105.000]") clicked=None
net: 1ff33c8142eb8875 hovered=None pointer=Some("[148.500,105.000]") clicked=None
active-layer: 1ff33c8142eb8875 hovered=None pointer=Some("[148.500,105.000]") clicked=None
overlays: 86301de6e1d196e0 hovered=None pointer=Some("[148.500,105.000]") clicked=None
zoomed-out: 4d1d1ca5f830625b hovered=Some(Pin { symbol: 15, pin: 3 }) pointer=Some("[148.500,105.000]") clicked=None
zoomed-in: 62051331bb9eb576 hovered=None pointer=Some("[148.500,105.000]") clicked=None
half-hidden: 9531fd14db27a25d hovered=None pointer=Some("[148.500,105.000]") clicked=None
"#;
