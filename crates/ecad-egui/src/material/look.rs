//! Colours of materials and signs for what has none, the same in the scene and in the legend.

use std::collections::BTreeSet;

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2};

use super::{Coloring, Mark, Material, RegionState};

/// Colours that also differ for most people who are colour-blind: those of Okabe and Ito, and of Paul
/// Tol. Grey, and red on white, are left to the signs.
const PALETTE: [[u8; 3]; 12] = [
    [0x00, 0x72, 0xb2],
    [0xe6, 0x9f, 0x00],
    [0x00, 0x9e, 0x73],
    [0xcc, 0x79, 0xa7],
    [0x56, 0xb4, 0xe9],
    [0xf0, 0xe4, 0x42],
    [0xd5, 0x5e, 0x00],
    [0x99, 0x33, 0x66],
    [0x44, 0xcc, 0xbb],
    [0x99, 0x99, 0x33],
    [0x6a, 0x5a, 0xcd],
    [0xdd, 0xcc, 0x99],
];

/// The colour of a slot. After each round of the palette the next one is darker or lighter.
fn slot_color(slot: usize) -> Color32 {
    let [r, g, b] = PALETTE[slot % PALETTE.len()];
    let shade = |v: u8| {
        let v = f32::from(v);
        (match slot / PALETTE.len() % 3 {
            0 => v,
            1 => v * 0.6,
            _ => v + (255.0 - v) * 0.5,
        }) as u8
    };
    Color32::from_rgb(shade(r), shade(g), shade(b))
}

/// A number for an id that is the same in every run (FNV-1a).
fn hash(id: &str) -> usize {
    let folded = id.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    (folded ^ (folded >> 15)) as usize
}

/// The colour of each material. A material goes to the slot of its id, or to the next free one, so
/// that one appended later moves none of those before it.
pub(crate) fn colors(materials: &[Material], coloring: Coloring) -> Vec<Color32> {
    let mut taken = BTreeSet::new();
    let mut slot = |i: usize, id: &str| {
        let round = i / PALETTE.len() * PALETTE.len();
        let free = (0..PALETTE.len())
            .map(|k| round + (hash(id) + k) % PALETTE.len())
            .find(|s| !taken.contains(s));
        let slot = free.unwrap_or(round);
        taken.insert(slot);
        slot
    };
    let of = |(i, m): (usize, &Material)| {
        let own = slot_color(slot(i, &m.id));
        match coloring {
            Coloring::Distinct => own,
            Coloring::Given => m.color.map_or(own, Color32::to_opaque),
        }
    };
    materials.iter().enumerate().map(of).collect()
}

/// How a surface is filled. The numbers are those of `u_pattern` in `scene.frag`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Sign {
    Plain = 0,
    Estimated = 1,
    Missing = 2,
    Conflicting = 3,
    Stale = 4,
    /// The two surfaces of an interface, in stripes that leave the other one to be seen.
    First = 5,
    Second = 6,
}

impl Sign {
    pub fn of(state: RegionState) -> Self {
        match state {
            RegionState::Assigned => Self::Plain,
            RegionState::Estimated => Self::Estimated,
            RegionState::Missing => Self::Missing,
            RegionState::Conflicting => Self::Conflicting,
            RegionState::Stale => Self::Stale,
        }
    }

    /// The colour below the sign, given that of the material.
    pub fn base(self, material: Option<Color32>) -> Color32 {
        match self {
            Self::Missing => Color32::from_gray(150),
            Self::Conflicting => Color32::from_rgb(240, 236, 236),
            Self::Stale => Color32::from_rgb(84, 80, 92),
            Self::First => Color32::from_rgb(0x22, 0xd3, 0xee),
            Self::Second => Color32::from_rgb(0xff, 0x7a, 0x1f),
            Self::Plain | Self::Estimated => material.unwrap_or(Color32::from_gray(150)),
        }
    }

    /// The colour of its lines or dots, as in `scene.frag`.
    fn ink(self, base: Color32) -> Color32 {
        match self {
            Self::Conflicting => Color32::from_rgb(209, 26, 46),
            Self::Stale => Color32::from_rgb(255, 189, 46),
            Self::Missing => Color32::from_gray(66),
            Self::Plain | Self::Estimated | Self::First | Self::Second => {
                let [r, g, b, _] = base.to_array();
                let light = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
                Color32::from_gray(if light > 115.0 { 20 } else { 235 })
            }
        }
    }
}

/// Slanted lines over a rectangle. The painter has to clip to it.
fn slanted(painter: &Painter, r: Rect, up: bool, every: f32, stroke: Stroke) {
    let mut x = r.left() - r.height();
    while x < r.right() {
        let (from, to) = if up {
            (r.bottom(), r.top())
        } else {
            (r.top(), r.bottom())
        };
        painter.line_segment([pos2(x, from), pos2(x + r.height(), to)], stroke);
        x += every;
    }
}

/// Fills a swatch of the legend.
pub(crate) fn paint_sign(painter: &Painter, r: Rect, sign: Sign, material: Option<Color32>) {
    let painter = painter.with_clip_rect(r.intersect(painter.clip_rect()));
    let base = sign.base(material);
    let ink = sign.ink(base);
    painter.rect_filled(r, 0.0, base);
    match sign {
        Sign::Plain | Sign::First | Sign::Second => {}
        Sign::Estimated => {
            for k in 0..8_u8 {
                let at =
                    r.min + egui::vec2(4.0 + 7.0 * f32::from(k / 2), 4.0 + 7.0 * f32::from(k % 2));
                painter.circle_filled(at, 1.6, ink);
            }
        }
        Sign::Missing => slanted(&painter, r, true, 7.0, Stroke::new(2.0, ink)),
        Sign::Conflicting => {
            slanted(&painter, r, true, 8.0, Stroke::new(1.8, ink));
            slanted(&painter, r, false, 8.0, Stroke::new(1.8, ink));
        }
        Sign::Stale => {
            for row in 0..3_u8 {
                let y = r.top() + 3.0 + 5.0 * f32::from(row);
                let mut x = r.left() - if row % 2 == 0 { 0.0 } else { 5.0 };
                while x < r.right() {
                    painter.line_segment([pos2(x, y), pos2(x + 6.0, y)], Stroke::new(1.8, ink));
                    x += 10.0;
                }
            }
        }
    }
}

impl Mark {
    pub fn color(self) -> Color32 {
        match self {
            Self::Bonded => Color32::from_rgb(0x4c, 0xb8, 0xff),
            Self::Isolated => Color32::from_rgb(0xff, 0x6a, 0xb0),
            Self::Resistance => Color32::from_rgb(0xff, 0xd0, 0x4d),
            Self::Unresolved => Color32::from_gray(200),
        }
    }

    /// Fills a convex shape on the screen: bonded is full, isolated has crossed lines, a resistance
    /// slanted ones and what is unresolved level ones.
    pub fn fill(self, points: &[Pos2]) -> Vec<Shape> {
        let color = self.color();
        let full = |strength: f32| {
            Shape::convex_polygon(
                points.to_vec(),
                color.gamma_multiply(strength),
                Stroke::NONE,
            )
        };
        let lines = |across: egui::Vec2| hatch(points, across, 7.0, Stroke::new(1.5, color));
        let mut out = Vec::new();
        match self {
            Self::Bonded => out.push(full(0.6)),
            Self::Isolated => {
                out.push(full(0.15));
                out.extend(lines(egui::vec2(1.0, 1.0)));
                out.extend(lines(egui::vec2(1.0, -1.0)));
            }
            Self::Resistance => {
                out.push(full(0.2));
                out.extend(lines(egui::vec2(1.0, 1.0)));
            }
            Self::Unresolved => {
                out.push(full(0.1));
                out.extend(lines(egui::vec2(0.0, 1.0)));
            }
        }
        out
    }
}

/// The parts inside a convex shape of the lines across `across`, `every` points apart. The lines are
/// fixed on the screen, so those of neighbouring shapes meet.
fn hatch(points: &[Pos2], across: egui::Vec2, every: f32, stroke: Stroke) -> Vec<Shape> {
    let across = across.normalized();
    let height = |p: &Pos2| p.to_vec2().dot(across) / every;
    let low = points.iter().map(height).fold(f32::INFINITY, f32::min);
    let high = points.iter().map(height).fold(f32::NEG_INFINITY, f32::max);
    // A shape seen from very near has no use for thousands of lines beside the screen.
    if !(low.is_finite() && high.is_finite()) || high - low > 2000.0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let edges = || points.iter().zip(points.iter().cycle().skip(1));
    for level in low.ceil() as i32..=high.floor() as i32 {
        let level = level as f32;
        let crossings = edges().filter_map(|(a, b)| {
            let (from, to) = (height(a) - level, height(b) - level);
            ((from < 0.0) != (to < 0.0)).then(|| a.lerp(*b, from / (from - to)))
        });
        if let [a, b] = crossings.collect::<Vec<_>>()[..] {
            out.push(Shape::line_segment([a, b], stroke));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn materials(ids: &[String]) -> Vec<Material> {
        ids.iter().map(|id| Material::new(id, id)).collect()
    }

    /// PV-MAT-3.2
    #[test]
    fn colours_differ_and_stay_when_a_material_is_appended() {
        let ids: Vec<String> = (0..36).map(|i| format!("material-{i}")).collect();
        let all = colors(&materials(&ids), Coloring::Distinct);
        let different: BTreeSet<_> = all.iter().map(Color32::to_array).collect();
        assert_eq!(different.len(), 36);
        for n in 0..36 {
            assert_eq!(colors(&materials(&ids[..n]), Coloring::Distinct), all[..n]);
        }
    }

    #[test]
    fn a_given_colour_is_used_only_when_asked_for() {
        let mut list = materials(&["a".into(), "b".into()]);
        list[0].color = Some(Color32::from_rgb(1, 2, 3));
        let own = colors(&list, Coloring::Distinct);
        assert_ne!(own[0], Color32::from_rgb(1, 2, 3));
        let given = colors(&list, Coloring::Given);
        assert_eq!(given, [Color32::from_rgb(1, 2, 3), own[1]]);
    }

    #[test]
    fn hatching_stays_inside_its_shape() {
        let shape = [pos2(0.0, 0.0), pos2(40.0, 5.0), pos2(30.0, 40.0)];
        let lines = hatch(
            &shape,
            egui::vec2(1.0, 1.0),
            7.0,
            Stroke::new(1.0, Color32::RED),
        );
        assert!(lines.len() >= 5, "{}", lines.len());
        let inside = Rect::from_points(&shape).expand(1.0);
        assert!(
            lines
                .iter()
                .all(|l| inside.contains_rect(l.visual_bounding_rect()))
        );
    }
}
