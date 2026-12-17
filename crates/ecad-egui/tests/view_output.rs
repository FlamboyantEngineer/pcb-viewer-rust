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
idle0: 34d5f5830b046a4a hovered=None pointer=None clicked=None
idle1: e56ffc4c6f886e9a hovered=None pointer=None clicked=None
idle2: e56ffc4c6f886e9a hovered=None pointer=None clicked=None
hover-centre: e56ffc4c6f886e9a hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-still: e56ffc4c6f886e9a hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-moved: 3749a200eec67001 hovered=Some(Component(63)) pointer=Some("[22.043,30.511]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pad(168)) Some(Via(28)) Some(Track(85)) Some(Component(86)) Some(Track(86)) Some(Via(29)) Some(Pad(177)) Some(Component(89)) Some(Track(89)) Some(Track(90)) Some(Pad(183)) Some(Track(91)) Some(Track(92)) Some(Track(93)) Some(Component(94)) Some(Track(94)) Some(Track(95)) None None Some(Component(72)) None None Some(Component(74)) Some(Component(75)) None None Some(Component(77)) None None Some(Component(79)) Some(Component(80)) None None Some(Component(82)) Some(Component(83)) None None None None None None Some(Component(62)) Some(Component(63)) None Some(Component(64)) None None None Some(Component(67)) Some(Component(68)) None None None Some(Component(71)) None None None None None None Some(Component(62)) None None None None None None Some(Component(67)) Some(Component(68)) None None None None None None None Some(Component(48)) None None Some(Component(50)) None None None Some(Component(53)) None None Some(Component(55)) Some(Component(56)) None None Some(Component(58)) None None None None Some(Pad(72)) Some(Via(12)) Some(Track(37)) None Some(Track(38)) Some(Via(13)) Some(Pad(81)) Some(Component(41)) Some(Track(41)) Some(Track(42)) Some(Track(43)) Some(Pad(88)) Some(Track(44)) Some(Track(45)) Some(Component(46)) Some(Track(46)) Some(Track(47)) None None Some(Component(24)) None None Some(Component(26)) None None Some(Component(28)) Some(Component(29)) None None Some(Component(31)) None None None Some(Component(34)) Some(Component(35)) None None None Some(Component(12)) None None Some(Component(14)) Some(Component(15)) None None Some(Component(17)) None None Some(Component(19)) Some(Component(20)) None None Some(Component(22)) Some(Component(23)) None None None Some(Component(12)) None None Some(Component(14)) None None None Some(Component(17)) None None Some(Component(19)) Some(Component(20)) None None Some(Component(22)) None None None None None None None Some(Component(2)) None Some(Via(1)) Some(Component(4)) None None None Some(Component(7)) Some(Pad(16)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: e56ffc4c6f886e9a hovered=None pointer=Some("[38.000,22.000]") clicked=Some([])
selected-dim: 1e0d1c7dea322920 hovered=None pointer=Some("[38.000,22.000]") clicked=None
net: 7effac0fd33b7945 hovered=None pointer=Some("[38.000,22.000]") clicked=None
active-layer: 16144227a2025a2e hovered=None pointer=Some("[38.000,22.000]") clicked=None
overlays: 25537c67cc04dc1f hovered=None pointer=Some("[38.000,22.000]") clicked=None
zoomed-out: ccc8b64c16461276 hovered=Some(Track(53)) pointer=Some("[38.000,22.000]") clicked=None
zoomed-in: 012ca0a10c92e651 hovered=None pointer=Some("[38.000,22.000]") clicked=None
half-hidden: 8562f3c52badecce hovered=None pointer=Some("[38.000,22.000]") clicked=None
"#;
const BOARD_BOTTOM: &str = r#"
idle0: 572db7b00428f164 hovered=None pointer=None clicked=None
idle1: 60268e8a180239c4 hovered=None pointer=None clicked=None
idle2: 60268e8a180239c4 hovered=None pointer=None clicked=None
hover-centre: 60268e8a180239c4 hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-still: 60268e8a180239c4 hovered=None pointer=Some("[38.000,22.000]") clicked=None
hover-moved: 60268e8a180239c4 hovered=None pointer=Some("[53.957,30.511]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Track(95)) Some(Track(94)) None Some(Track(93)) Some(Track(92)) Some(Pad(184)) Some(Track(91)) Some(Via(30)) Some(Track(89)) None Some(Track(88)) Some(Via(29)) Some(Pad(174)) None Some(Track(85)) Some(Via(28)) None None None None None None None None None None None None None Some(Component(76)) None None None None None None None None None None Some(Component(70)) None None None None None None Some(Component(65)) None None None None None None Some(Component(60)) None None None None Some(Component(70)) None None None None None None Some(Component(65)) None None None None None None Some(Component(60)) None None None None None None None None None None None None None None None None None None None None None Some(Track(47)) Some(Track(46)) None Some(Track(45)) Some(Track(44)) Some(Track(43)) Some(Pad(87)) Some(Via(14)) Some(Track(41)) None Some(Track(40)) Some(Via(13)) Some(Track(38)) Some(Component(38)) Some(Track(37)) Some(Via(12)) None None None None None None None None Some(Component(32)) None None None None None None Some(Component(27)) None None None None None None None None None None None None None None None None Some(Component(16)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Component(10)) None None None None None None Some(Component(5)) None Some(Via(1)) None None None None Some(Pad(0)) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 60268e8a180239c4 hovered=None pointer=Some("[38.000,22.000]") clicked=Some([])
selected-dim: eea5ab3505f6b7e5 hovered=None pointer=Some("[38.000,22.000]") clicked=None
net: 045e89c5efe0cb8a hovered=None pointer=Some("[38.000,22.000]") clicked=None
active-layer: 3f8f84f39f1e3e2c hovered=None pointer=Some("[38.000,22.000]") clicked=None
overlays: 2ac748ccf5bf4add hovered=None pointer=Some("[38.000,22.000]") clicked=None
zoomed-out: 5aec12f51d14cd97 hovered=Some(Track(53)) pointer=Some("[38.000,22.000]") clicked=None
zoomed-in: d46b7878eb76a661 hovered=None pointer=Some("[38.000,22.000]") clicked=None
half-hidden: 00508732c751aad0 hovered=None pointer=Some("[38.000,22.000]") clicked=None
"#;
const KICAD_SHEET: &str = r#"
idle0: eaad84a25a5489f0 hovered=None pointer=None clicked=None
idle1: eaad84a25a5489f0 hovered=None pointer=None clicked=None
idle2: eaad84a25a5489f0 hovered=None pointer=None clicked=None
hover-centre: eaad84a25a5489f0 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-still: eaad84a25a5489f0 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-moved: eaad84a25a5489f0 hovered=None pointer=Some("[89.258,136.596]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 24, pin: 0 }) None Some(Pin { symbol: 25, pin: 0 }) None Some(Wire(26)) None None Some(Pin { symbol: 27, pin: 0 }) None Some(Wire(28)) None None Some(Pin { symbol: 29, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 18, pin: 0 }) None Some(Pin { symbol: 19, pin: 0 }) None Some(Wire(20)) None None Some(Pin { symbol: 21, pin: 0 }) None Some(Wire(22)) None None Some(Pin { symbol: 23, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 12, pin: 0 }) None Some(Pin { symbol: 13, pin: 0 }) None Some(Wire(14)) None None Some(Pin { symbol: 15, pin: 0 }) None Some(Wire(16)) None None Some(Pin { symbol: 17, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 6, pin: 0 }) None Some(Pin { symbol: 7, pin: 0 }) None Some(Wire(8)) None None Some(Pin { symbol: 9, pin: 0 }) None Some(Wire(10)) None None Some(Pin { symbol: 11, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 0, pin: 0 }) None Some(Pin { symbol: 1, pin: 0 }) None Some(Wire(2)) None None Some(Pin { symbol: 3, pin: 0 }) None Some(Wire(4)) None None Some(Pin { symbol: 5, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: eaad84a25a5489f0 hovered=None pointer=Some("[148.500,105.000]") clicked=Some([])
selected-dim: 1b6e040f0acbadaf hovered=None pointer=Some("[148.500,105.000]") clicked=None
net: eaad84a25a5489f0 hovered=None pointer=Some("[148.500,105.000]") clicked=None
active-layer: eaad84a25a5489f0 hovered=None pointer=Some("[148.500,105.000]") clicked=None
overlays: 1b0027ece6c7f7d7 hovered=None pointer=Some("[148.500,105.000]") clicked=None
zoomed-out: ab18768c86d82717 hovered=Some(Pin { symbol: 15, pin: 3 }) pointer=Some("[148.500,105.000]") clicked=None
zoomed-in: d908612929a9ae31 hovered=None pointer=Some("[148.500,105.000]") clicked=None
half-hidden: b32355ad0d51dd6f hovered=None pointer=Some("[148.500,105.000]") clicked=None
"#;
const ALTIUM_SHEET: &str = r#"
idle0: 4c398258fb72f0eb hovered=None pointer=None clicked=None
idle1: 66d2587da749f6c3 hovered=None pointer=None clicked=None
idle2: 66d2587da749f6c3 hovered=None pointer=None clicked=None
hover-centre: 66d2587da749f6c3 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-still: 66d2587da749f6c3 hovered=None pointer=Some("[148.500,105.000]") clicked=None
hover-moved: 66d2587da749f6c3 hovered=None pointer=Some("[89.258,136.596]") clicked=None
sweep: None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 24, pin: 0 }) None Some(Wire(25)) None Some(Wire(26)) None None Some(Pin { symbol: 27, pin: 0 }) None Some(Wire(28)) None None Some(Pin { symbol: 29, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 18, pin: 0 }) None Some(Wire(19)) None Some(Wire(20)) None None Some(Pin { symbol: 21, pin: 0 }) None Some(Wire(22)) None None Some(Pin { symbol: 23, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 12, pin: 0 }) None Some(Wire(13)) None Some(Wire(14)) None None Some(Pin { symbol: 15, pin: 0 }) None Some(Wire(16)) None None Some(Pin { symbol: 17, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 6, pin: 0 }) None None None Some(Wire(8)) None None Some(Pin { symbol: 9, pin: 0 }) None Some(Wire(10)) None None Some(Pin { symbol: 11, pin: 0 }) None None None None None None None None None None None None None None None None None None None None None None None None None Some(Pin { symbol: 0, pin: 0 }) None None None Some(Wire(2)) None None Some(Pin { symbol: 3, pin: 0 }) None Some(Wire(4)) None None Some(Pin { symbol: 5, pin: 1 }) None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None None
click: 66d2587da749f6c3 hovered=None pointer=Some("[148.500,105.000]") clicked=Some([])
selected-dim: b20aad2debde0860 hovered=None pointer=Some("[148.500,105.000]") clicked=None
net: 66d2587da749f6c3 hovered=None pointer=Some("[148.500,105.000]") clicked=None
active-layer: 66d2587da749f6c3 hovered=None pointer=Some("[148.500,105.000]") clicked=None
overlays: 43aaf661da9f2f8a hovered=None pointer=Some("[148.500,105.000]") clicked=None
zoomed-out: e6dc9514a396ba72 hovered=Some(Pin { symbol: 15, pin: 3 }) pointer=Some("[148.500,105.000]") clicked=None
zoomed-in: 9872cb3f80ce7f84 hovered=None pointer=Some("[148.500,105.000]") clicked=None
half-hidden: 5ef2c79886e3a427 hovered=None pointer=Some("[148.500,105.000]") clicked=None
"#;
