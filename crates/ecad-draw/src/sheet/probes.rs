//! Probes of a circuit simulation.

use ecad_model::geometry::{HAlign, Point, Text, VAlign, mm};
use ecad_model::schematic::{SimProbe, SimProbeKind};

use super::{B, SheetTheme, col};
use crate::{Owner, Prim, Pt, Rgba, pt};

/// Where the flag begins, right of and above the probed point, in millimetres.
const OFFSET: f32 = 1.5;
/// Height of the flag.
const HEIGHT: f32 = 2.2;
/// Height of the texts.
const TEXT: f64 = 1.27;
/// How much of an inactive probe is left.
const FADED: f32 = 0.35;

/// The colour of a probe that has none of its own.
fn color_of(kind: SimProbeKind) -> Rgba {
    match kind {
        SimProbeKind::Voltage | SimProbeKind::DifferencePlus => Rgba::hex(0x15_65c0),
        SimProbeKind::DifferenceMinus => Rgba::hex(0x45_5a64),
        SimProbeKind::Current => Rgba::hex(0xc6_2828),
        SimProbeKind::Power => Rgba::hex(0x6a_1b9a),
    }
}

/// `color` with most of the paper's colour in it.
fn faded(color: Rgba, theme: &SheetTheme) -> Rgba {
    let mix = |a: u8, b: u8| (f32::from(a) * FADED + f32::from(b) * (1.0 - FADED)).round() as u8;
    let ([r, g, b, a], [pr, pg, pb, _]) = (color.0, theme.background.0);
    Rgba([mix(r, pr), mix(g, pg), mix(b, pb), a])
}

/// White or black, whichever reads better on `color`.
fn ink_on(color: Rgba) -> Rgba {
    let [r, g, b, _] = color.0.map(u32::from);
    let light = (299 * r + 587 * g + 114 * b) / 1000;
    Rgba::hex(if light > 150 { 0x00_0000 } else { 0xff_ffff })
}

/// A flag with the sign of what is measured. Its tip is on the probed point, and the name and value stand beside it.
pub(super) fn probe(b: &mut B<'_>, p: &SimProbe, owner: Owner) {
    let own = col(p.color, color_of(p.kind));
    let color = if p.inactive { faded(own, b.theme) } else { own };
    let [x, y] = pt(p.position);
    let (left, bottom) = (x + OFFSET, y + OFFSET);
    let sign = p.kind.sign();
    let right = left + if sign.len() > 1 { 3.0 } else { HEIGHT };
    let top = bottom + HEIGHT;
    let flag: Vec<Pt> = vec![
        [x, y],
        [left + 0.9, bottom],
        [right, bottom],
        [right, top],
        [left, top],
        [left, bottom + 0.9],
    ];
    b.push(Prim::Fill { rings: vec![flag] }, color, Some(owner));
    let mut text = |text: String, x: f32, h_align: HAlign, ink: Rgba| {
        let at = Point::new(mm(f64::from(x)), mm(f64::from(f32::midpoint(bottom, top))));
        let mut t = Text::new(text, at);
        t.style.height = mm(TEXT);
        t.style.h_align = h_align;
        t.style.v_align = VAlign::Middle;
        b.drawn_text(&t, ink, Some(owner), false);
    };
    text(
        sign.to_owned(),
        f32::midpoint(left, right),
        HAlign::Center,
        ink_on(color),
    );
    let shown: Vec<&str> = [p.name.as_str(), p.value.as_str()]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect();
    text(shown.join("  "), right + 0.6, HAlign::Left, color);
}
