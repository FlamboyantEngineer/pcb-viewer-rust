//! Colours of materials and signs for what has none, the same in the scene and in the legend.

use std::collections::BTreeSet;

use ecad_field::V3;
use ecad_field::geometry::{add, cross, dot, length, scaled, sub};
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2};
use pcb_scene3d::math::clip_convex;

use super::{Coloring, ContactPatch, Link, Material, RegionState};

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

/// How each round of the palette differs from the first: toward black or white, and by which share.
const ROUNDS: [(f32, f32); 7] = [
    (0.0, 0.0),
    (0.0, 0.4),
    (255.0, 0.5),
    (0.0, 0.2),
    (255.0, 0.25),
    (0.0, 0.6),
    (255.0, 0.75),
];

/// The colour of a slot. After each round of the palette the next one is darker or lighter.
fn slot_color(slot: usize) -> [u8; 3] {
    let [r, g, b] = PALETTE[slot % PALETTE.len()];
    let (toward, share) = ROUNDS[slot / PALETTE.len() % ROUNDS.len()];
    let shade = |v: u8| {
        let v = f32::from(v);
        (v + (toward - v) * share) as u8
    };
    [shade(r), shade(g), shade(b)]
}

/// A number for an id that is the same in every run (FNV-1a).
fn hash(id: &str) -> usize {
    let folded = id.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    (folded ^ (folded >> 15)) as usize
}

/// The 256 sRGB texels for categorical cell inspection. These are the same 84
/// distinct colours as the material view, repeated to fill a field palette.
pub fn region_colors() -> &'static [[u8; 3]] {
    static SWATCHES: std::sync::LazyLock<[[u8; 3]; 256]> =
        std::sync::LazyLock::new(|| std::array::from_fn(slot_color));
    SWATCHES.as_slice()
}

/// Indices into the region palette in material order. Appending a material
/// leaves the slots of earlier materials intact, including after a collision.
pub fn material_slots(materials: &[Material]) -> impl Iterator<Item = usize> + '_ {
    let mut taken = BTreeSet::new();
    materials.iter().enumerate().map(move |(i, material)| {
        let round = i / PALETTE.len() * PALETTE.len();
        let free = (0..PALETTE.len())
            .map(|k| round + (hash(&material.id) + k) % PALETTE.len())
            .find(|s| !taken.contains(s));
        let slot = free.unwrap_or(round);
        taken.insert(slot);
        slot % (PALETTE.len() * ROUNDS.len())
    })
}

pub(crate) fn colors(materials: &[Material], coloring: Coloring) -> Vec<Color32> {
    let slots = material_slots(materials);
    let of = |(i, m): (usize, &Material)| {
        let [r, g, b] = slot_color(i);
        let own = Color32::from_rgb(r, g, b);
        match coloring {
            Coloring::Distinct => own,
            Coloring::Given => m.color.map_or(own, |[r, g, b]| Color32::from_rgb(r, g, b)),
        }
    };
    slots.zip(materials).map(of).collect()
}

/// How a [`Link`] is drawn, beside its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Bonded,
    Isolated,
    Resistance,
    Unresolved,
}

impl From<&Link> for Mark {
    fn from(link: &Link) -> Self {
        match link {
            Link::Bonded => Self::Bonded,
            Link::Isolated => Self::Isolated,
            Link::Resistance { .. } => Self::Resistance,
            _ => Self::Unresolved,
        }
    }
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
            _ => Self::Stale,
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
pub(crate) fn slanted(painter: &Painter, r: Rect, up: bool, every: f32, stroke: Stroke) {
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

    /// How strongly the whole patch is coloured, from 0 to 1.
    pub fn strength(self) -> f32 {
        match self {
            Self::Bonded => 0.6,
            Self::Isolated => 0.15,
            Self::Resistance => 0.2,
            Self::Unresolved => 0.1,
        }
    }

    /// Across which directions it has stripes: isolated has crossed ones, a resistance slanted ones
    /// and what is unresolved level ones.
    fn across(self) -> &'static [egui::Vec2] {
        const UP: egui::Vec2 = egui::vec2(1.0, 1.0);
        const DOWN: egui::Vec2 = egui::vec2(1.0, -1.0);
        const LEVEL: egui::Vec2 = egui::vec2(0.0, 1.0);
        match self {
            Self::Bonded => &[],
            Self::Isolated => &[UP, DOWN],
            Self::Resistance => &[UP],
            Self::Unresolved => &[LEVEL],
        }
    }

    /// Fills a convex shape of the legend.
    pub fn fill(self, points: &[Pos2]) -> Vec<Shape> {
        let color = self.color();
        let fill = |points, color| Shape::convex_polygon(points, color, Stroke::NONE);
        let mut out = vec![fill(points.to_vec(), color.gamma_multiply(self.strength()))];
        let flat = points.iter().map(|p| [p.x, p.y, 0.0].map(f64::from));
        let flat: Vec<V3> = flat.collect();
        for across in self.across() {
            let across = [across.x, across.y, 0.0].map(f64::from);
            for stripe in stripes(&flat, across, 7.0) {
                let points = stripe.iter().map(|p| pos2(p[0] as f32, p[1] as f32));
                out.push(fill(points.collect(), color));
            }
        }
        out
    }

    /// The stripes on a flat convex shape of the scene. They depend on the place in the scene alone,
    /// so those of neighbouring shapes meet.
    pub fn stripes_on(self, shape: &[V3], step: f64) -> Vec<Vec<V3>> {
        let Some(first) = shape.first() else {
            return Vec::new();
        };
        // The shape is laid along the two axes that it faces least, as in `scene.frag`.
        let edges = shape.iter().zip(shape.iter().cycle().skip(1));
        let normal = edges.fold([0.0; 3], |sum, (a, b)| {
            add(sum, cross(sub(*a, *first), sub(*b, *first)))
        });
        let [x, y, z] = normal.map(f64::abs);
        let (u, v) = if z >= x.max(y) {
            (0, 1)
        } else if y >= x {
            (0, 2)
        } else {
            (1, 2)
        };
        let across = self.across().iter().map(|way| {
            let mut across = [0.0; 3];
            (across[u], across[v]) = (f64::from(way.x), f64::from(way.y));
            across
        });
        across.flat_map(|a| stripes(shape, a, step)).collect()
    }
}

/// The size of a pattern on a surface of this area: the same share of a small and of a large one.
pub(crate) fn period(area: f64) -> f32 {
    (area.max(0.0).sqrt() / 10.0) as f32
}

/// The distance between the stripes of a patch, in millimetres.
pub(crate) fn patch_step(patch: &ContactPatch) -> f64 {
    let corner = |p: &[f64; 3], a: &[f64; 3], b: &[f64; 3]| length(cross(sub(*a, *p), sub(*b, *p)));
    let sizes = patch.polygons.iter().filter_map(|polygon| {
        let (first, rest) = polygon.split_first()?;
        let pairs = rest.iter().zip(rest.iter().skip(1));
        Some(pairs.map(|(a, b)| corner(first, a, b)).sum::<f64>() / 2.0)
    });
    f64::from(period(sizes.sum()))
}

/// The share of a step that a stripe takes.
const STRIPE: f64 = 0.25;

/// The parts of a convex shape in stripes across `across`, one every `every`.
fn stripes(shape: &[V3], across: V3, every: f64) -> Vec<Vec<V3>> {
    let way = scaled(across, 1.0 / (length(across) * every));
    let height = |p: V3| dot(p, way);
    let heights = || shape.iter().map(|p| height(*p));
    let low = heights().fold(f64::INFINITY, f64::min);
    let high = heights().fold(f64::NEG_INFINITY, f64::max);
    // Without a size there is no number of stripes.
    if !(low.is_finite() && high.is_finite()) || high - low > 2000.0 {
        return Vec::new();
    }
    let levels = low.floor() as i32..=high.floor() as i32;
    let stripes = levels.map(f64::from).map(|level| {
        let above = clip_convex(shape, |p| height(p) - level);
        clip_convex(&above, |p| level + STRIPE - height(p))
    });
    stripes.filter(|s| s.len() > 2).collect()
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
        let ids: Vec<String> = (0..84).map(|i| format!("material-{i}")).collect();
        let all = colors(&materials(&ids), Coloring::Distinct);
        let different: BTreeSet<_> = all.iter().map(Color32::to_array).collect();
        assert_eq!(different.len(), 84);
        for (i, slot) in material_slots(&materials(&ids)).enumerate() {
            assert_eq!(region_colors()[slot], all[i].to_array()[..3]);
        }
        for n in 0..84 {
            assert_eq!(colors(&materials(&ids[..n]), Coloring::Distinct), all[..n]);
        }
    }

    #[test]
    fn a_given_colour_is_used_only_when_asked_for() {
        let mut list = materials(&["a".into(), "b".into()]);
        list[0].color = Some([1, 2, 3]);
        let own = colors(&list, Coloring::Distinct);
        assert_ne!(own[0], Color32::from_rgb(1, 2, 3));
        let given = colors(&list, Coloring::Given);
        assert_eq!(given, [Color32::from_rgb(1, 2, 3), own[1]]);
    }

    /// PV-MAT-5.7: stripes stay in their shape and lie on the plane that it is in.
    #[test]
    fn stripes_lie_on_the_shape() {
        let shape = [
            [0.0, 0.0, 1.0],
            [8.0, 0.0, 1.0],
            [8.0, 6.0, 4.0],
            [0.0, 6.0, 4.0],
        ];
        let stripes = Mark::Isolated.stripes_on(&shape, 0.5);
        assert!(stripes.len() > 20, "{}", stripes.len());
        for [x, y, z] in stripes.into_iter().flatten() {
            assert!((z - 1.0 - y / 2.0).abs() < 1e-5, "off the plane");
            assert!((-1e-5..=8.0 + 1e-5).contains(&x) && (-1e-5..=6.0 + 1e-5).contains(&y));
        }
        assert_eq!(Mark::Bonded.stripes_on(&shape, 0.5).len(), 0);
        assert_eq!(Mark::Isolated.stripes_on(&shape, 0.0).len(), 0);
    }

    /// PV-MAT-5.7: a shape in two pieces has the stripes of the whole.
    #[test]
    fn stripes_of_neighbours_meet() {
        let ring = |a: f64, b: f64| [[a, 0.0, 0.0], [b, 0.0, 0.0], [b, 4.0, 0.0], [a, 4.0, 0.0]];
        let ends = |a, b, x: f64| {
            let all = Mark::Resistance.stripes_on(&ring(a, b), 1.0);
            let on = all
                .into_iter()
                .flatten()
                .filter(|p| (p[0] - x).abs() < 1e-5);
            let mut heights: Vec<i64> = on.map(|p| (p[1] * 1e3).round() as i64).collect();
            heights.sort_unstable();
            heights
        };
        assert_ne!(ends(0.0, 3.0, 3.0).len(), 0);
        assert_eq!(ends(0.0, 3.0, 3.0), ends(3.0, 7.0, 3.0));
    }
}
