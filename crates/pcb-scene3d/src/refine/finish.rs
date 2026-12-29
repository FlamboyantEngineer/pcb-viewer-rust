//! The metals and plastics that the colours of a supplied model can become.

use ecad_model::geometry::Color;

use crate::{Material, srgb_to_linear};

/// What a [`Finish`] is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FinishKind {
    /// Reflects its surroundings in its own colour.
    Metal,
    /// Coloured below a clear gloss.
    Plastic,
}

/// A material that a part of a model can have.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Finish {
    /// Names it in files and choices, such as `gold` or `plastic-jet-black`.
    pub id: &'static str,
    /// Its name for a reader.
    pub name: &'static str,
    /// Metal or plastic.
    pub kind: FinishKind,
    /// Its number in the RAL Classic collection, by which plastics are ordered.
    pub ral: Option<u16>,
    /// sRGB colour. That of a RAL number is an approximation for a screen.
    pub color: Color,
    /// [`Material::metallic`].
    pub metallic: f32,
    /// [`Material::roughness`].
    pub roughness: f32,
}

const fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color { r, g, b, a: 255 }
}

const fn metal(id: &'static str, name: &'static str, color: [u8; 3], roughness: f32) -> Finish {
    Finish {
        id,
        name,
        kind: FinishKind::Metal,
        ral: None,
        color: rgb(color),
        metallic: 0.95,
        roughness,
    }
}

const fn plastic(id: &'static str, name: &'static str, ral: u16, color: [u8; 3]) -> Finish {
    Finish {
        id,
        name,
        kind: FinishKind::Plastic,
        ral: if ral == 0 { None } else { Some(ral) },
        color: rgb(color),
        metallic: 0.0,
        roughness: 0.45,
    }
}

impl Finish {
    /// The material with this finish, `alpha` being 1 for one that cannot be seen through.
    pub fn material(&self, alpha: f32) -> Material {
        let mut out = Material::srgb(self.id, self.color, self.metallic, self.roughness);
        out.color[3] = alpha;
        out
    }
}

/// Every finish: the metals first, then the plastics by their number.
pub const FINISHES: &[Finish] = &[
    metal("metal", "Shiny metal", [0xb0, 0xb4, 0xba], 0.24),
    metal("gold", "Gold", [0xe6, 0xb7, 0x54], 0.24),
    metal("copper", "Copper", [0xc5, 0x76, 0x40], 0.32),
    metal("brass", "Brass", [0xcf, 0xb5, 0x5a], 0.30),
    metal("dark-metal", "Dark metal", [0x6b, 0x6e, 0x73], 0.34),
    // Its fine crystals scatter much of the light.
    Finish {
        metallic: 0.7,
        ..metal("matte-tin", "Matte tin", [0xc6, 0xc5, 0xc0], 0.85)
    },
    plastic("plastic-natural", "Natural nylon", 0, [0xec, 0xe6, 0xd2]),
    plastic("plastic-beige", "Beige", 1001, [0xd0, 0xb0, 0x84]),
    plastic(
        "plastic-signal-yellow",
        "Signal yellow",
        1003,
        [0xf9, 0xa8, 0x00],
    ),
    plastic(
        "plastic-oyster-white",
        "Oyster white",
        1013,
        [0xe3, 0xd9, 0xc6],
    ),
    plastic("plastic-ivory", "Ivory", 1014, [0xdd, 0xc4, 0x9a]),
    plastic(
        "plastic-light-ivory",
        "Light ivory",
        1015,
        [0xe6, 0xd2, 0xb5],
    ),
    plastic(
        "plastic-sulfur-yellow",
        "Sulfur yellow",
        1016,
        [0xf1, 0xdd, 0x38],
    ),
    plastic(
        "plastic-zinc-yellow",
        "Zinc yellow",
        1018,
        [0xfa, 0xca, 0x30],
    ),
    plastic(
        "plastic-traffic-yellow",
        "Traffic yellow",
        1023,
        [0xf7, 0xb5, 0x00],
    ),
    plastic(
        "plastic-luminous-yellow",
        "Luminous yellow",
        1026,
        [0xff, 0xff, 0x00],
    ),
    plastic(
        "plastic-pastel-orange",
        "Pastel orange",
        2003,
        [0xfa, 0x84, 0x2b],
    ),
    plastic(
        "plastic-pure-orange",
        "Pure orange",
        2004,
        [0xe7, 0x5b, 0x12],
    ),
    plastic(
        "plastic-luminous-orange",
        "Luminous orange",
        2005,
        [0xff, 0x4b, 0x11],
    ),
    plastic(
        "plastic-traffic-orange",
        "Traffic orange",
        2009,
        [0xe1, 0x55, 0x01],
    ),
    plastic("plastic-flame-red", "Flame red", 3000, [0xab, 0x25, 0x24]),
    plastic("plastic-ruby-red", "Ruby red", 3003, [0x8d, 0x1d, 0x2c]),
    plastic("plastic-wine-red", "Wine red", 3005, [0x5e, 0x20, 0x28]),
    plastic("plastic-light-pink", "Light pink", 3015, [0xe1, 0xa6, 0xad]),
    plastic("plastic-rose", "Rose", 3017, [0xd3, 0x54, 0x5f]),
    plastic(
        "plastic-traffic-red",
        "Traffic red",
        3020,
        [0xc1, 0x12, 0x1c],
    ),
    plastic(
        "plastic-luminous-red",
        "Luminous red",
        3024,
        [0xf8, 0x20, 0x20],
    ),
    plastic("plastic-red-lilac", "Red lilac", 4001, [0x8a, 0x5a, 0x83]),
    plastic(
        "plastic-heather-violet",
        "Heather violet",
        4003,
        [0xd1, 0x5b, 0x8f],
    ),
    plastic("plastic-blue-lilac", "Blue lilac", 4005, [0x76, 0x68, 0x9a]),
    plastic(
        "plastic-traffic-purple",
        "Traffic purple",
        4006,
        [0x90, 0x33, 0x73],
    ),
    plastic(
        "plastic-signal-violet",
        "Signal violet",
        4008,
        [0x84, 0x4c, 0x82],
    ),
    plastic(
        "plastic-ultramarine-blue",
        "Ultramarine blue",
        5002,
        [0x00, 0x38, 0x7b],
    ),
    plastic(
        "plastic-sapphire-blue",
        "Sapphire blue",
        5003,
        [0x1f, 0x38, 0x55],
    ),
    plastic(
        "plastic-signal-blue",
        "Signal blue",
        5005,
        [0x00, 0x53, 0x87],
    ),
    plastic(
        "plastic-gentian-blue",
        "Gentian blue",
        5010,
        [0x00, 0x4f, 0x7c],
    ),
    plastic("plastic-light-blue", "Light blue", 5012, [0x00, 0x89, 0xb6]),
    plastic(
        "plastic-cobalt-blue",
        "Cobalt blue",
        5013,
        [0x19, 0x31, 0x53],
    ),
    plastic("plastic-sky-blue", "Sky blue", 5015, [0x00, 0x7c, 0xb0]),
    plastic(
        "plastic-traffic-blue",
        "Traffic blue",
        5017,
        [0x00, 0x5b, 0x8c],
    ),
    plastic(
        "plastic-turquoise-blue",
        "Turquoise blue",
        5018,
        [0x05, 0x8b, 0x8c],
    ),
    plastic(
        "plastic-pastel-blue",
        "Pastel blue",
        5024,
        [0x60, 0x93, 0xac],
    ),
    // The blue of USB 3 connectors, which is Pantone 300 C and has no RAL number near it.
    plastic("plastic-usb-blue", "USB 3 blue", 0, [0x00, 0x5e, 0xb8]),
    plastic(
        "plastic-electric-blue",
        "Electric blue",
        0,
        [0x2f, 0x55, 0xe0],
    ),
    plastic(
        "plastic-emerald-green",
        "Emerald green",
        6001,
        [0x36, 0x67, 0x35],
    ),
    plastic("plastic-leaf-green", "Leaf green", 6002, [0x32, 0x59, 0x28]),
    plastic("plastic-moss-green", "Moss green", 6005, [0x11, 0x42, 0x32]),
    plastic(
        "plastic-turquoise-green",
        "Turquoise green",
        6016,
        [0x00, 0x69, 0x4c],
    ),
    plastic(
        "plastic-yellow-green",
        "Yellow green",
        6018,
        [0x61, 0x99, 0x3b],
    ),
    plastic(
        "plastic-pastel-green",
        "Pastel green",
        6019,
        [0xb9, 0xce, 0xac],
    ),
    plastic(
        "plastic-traffic-green",
        "Traffic green",
        6024,
        [0x00, 0x83, 0x51],
    ),
    plastic(
        "plastic-light-green",
        "Light green",
        6027,
        [0x7e, 0xba, 0xb5],
    ),
    plastic("plastic-mint-green", "Mint green", 6029, [0x00, 0x6f, 0x3d]),
    plastic("plastic-pure-green", "Pure green", 6037, [0x00, 0x8b, 0x29]),
    plastic(
        "plastic-luminous-green",
        "Luminous green",
        6038,
        [0x00, 0xb5, 0x1a],
    ),
    plastic(
        "plastic-silver-gray",
        "Silver gray",
        7001,
        [0x8c, 0x96, 0x9d],
    ),
    plastic(
        "plastic-signal-gray",
        "Signal gray",
        7004,
        [0x9b, 0x9b, 0x9b],
    ),
    plastic("plastic-iron-gray", "Iron gray", 7011, [0x52, 0x59, 0x5d]),
    plastic(
        "plastic-anthracite-gray",
        "Anthracite gray",
        7016,
        [0x38, 0x3e, 0x42],
    ),
    plastic(
        "plastic-pebble-gray",
        "Pebble gray",
        7032,
        [0xb5, 0xb0, 0xa1],
    ),
    plastic("plastic-light-gray", "Light gray", 7035, [0xc5, 0xc7, 0xc4]),
    plastic("plastic-dusty-gray", "Dusty gray", 7037, [0x7a, 0x7b, 0x7a]),
    plastic("plastic-telegray", "Telegray", 7046, [0x82, 0x89, 0x8e]),
    plastic("plastic-clay-brown", "Clay brown", 8003, [0x7e, 0x4b, 0x26]),
    plastic("plastic-nut-brown", "Nut brown", 8011, [0x5a, 0x38, 0x26]),
    plastic(
        "plastic-sepia-brown",
        "Sepia brown",
        8014,
        [0x49, 0x39, 0x2d],
    ),
    plastic(
        "plastic-chocolate-brown",
        "Chocolate brown",
        8017,
        [0x44, 0x2f, 0x29],
    ),
    plastic(
        "plastic-orange-brown",
        "Orange brown",
        8023,
        [0xa4, 0x57, 0x29],
    ),
    plastic("plastic-cream", "Cream", 9001, [0xe9, 0xe0, 0xd2]),
    plastic("plastic-gray-white", "Gray white", 9002, [0xd7, 0xd5, 0xcb]),
    plastic(
        "plastic-signal-white",
        "Signal white",
        9003,
        [0xec, 0xec, 0xe7],
    ),
    plastic("plastic-pure-white", "Pure white", 9010, [0xf1, 0xec, 0xe1]),
    plastic(
        "plastic-traffic-white",
        "Traffic white",
        9016,
        [0xf1, 0xf0, 0xea],
    ),
    plastic(
        "plastic-signal-black",
        "Signal black",
        9004,
        [0x2b, 0x2b, 0x2c],
    ),
    plastic("plastic-jet-black", "Jet black", 9005, [0x0e, 0x0e, 0x10]),
];

/// The finish with an id.
pub fn finish(id: &str) -> Option<&'static Finish> {
    FINISHES.iter().find(|f| f.id == id)
}

/// Chroma up to which a colour counts as a gray. The greys of CAD programs lean to blue.
const GRAY: f64 = 18.0;
/// Lightness below which a gray is a black plastic, and from which it is a white one.
const BLACK: f64 = 35.0;
const WHITE: f64 = 93.0;
/// Lightness from which a gray that leans to yellow is undyed plastic.
const NATURAL: f64 = 88.0;
/// Hues of gold, brass, copper and orange, degrees.
const GOLD: std::ops::Range<f64> = 42.0..95.0;

/// The finish that a colour most likely stands for: grays are shiny metal, orange tones gold, and
/// all else the plastic with the nearest colour. What can be seen through is plastic.
///
/// ```
/// use ecad_model::geometry::Color;
/// use pcb_scene3d::refine::suggest;
///
/// assert_eq!(suggest(Color::rgb(0xc0, 0xc0, 0xc0), false).id, "metal");
/// assert_eq!(suggest(Color::rgb(0xff, 0xcf, 0x80), false).id, "gold");
/// assert_eq!(suggest(Color::rgb(0x14, 0x14, 0x16), false).id, "plastic-jet-black");
/// ```
pub fn suggest(color: Color, is_clear: bool) -> &'static Finish {
    let [l, a, b] = lab(color);
    let chroma = a.hypot(b);
    let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
    let by_id = |id| finish(id).unwrap_or(&FINISHES[0]);
    if is_clear {
        return nearest([l, a, b]);
    }
    let is_yellowish = chroma >= 4.0 && (60.0..115.0).contains(&hue);
    if chroma < GRAY && (BLACK..WHITE).contains(&l) && !(is_yellowish && l >= NATURAL) {
        return by_id("metal");
    }
    if chroma >= GRAY && GOLD.contains(&hue) && l >= BLACK {
        return by_id("gold");
    }
    nearest([l, a, b])
}

/// The plastic whose colour looks most alike.
fn nearest(color: [f64; 3]) -> &'static Finish {
    let plastics = FINISHES.iter().filter(|f| f.kind == FinishKind::Plastic);
    let away = |f: &&Finish| {
        let of = lab(f.color);
        difference(color, of)
    };
    (plastics.min_by(|a, b| away(a).total_cmp(&away(b)))).unwrap_or(&FINISHES[0])
}

/// How different two colours look, by the CIE94 formula: a difference of chroma counts less
/// between strong colours, so that the hue decides.
fn difference(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (ca, cb) = (a[1].hypot(a[2]), b[1].hypot(b[2]));
    let dc = ca - cb;
    let dh2 = ((a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2) - dc * dc).max(0.0);
    let (sc, sh) = (1.0 + 0.045 * ca, 1.0 + 0.015 * ca);
    ((a[0] - b[0]).powi(2) + (dc / sc).powi(2) + dh2 / (sh * sh)).sqrt()
}

/// CIE L*a*b* under D65.
fn lab(c: Color) -> [f64; 3] {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| f64::from(srgb_to_linear(f32::from(v) / 255.0)));
    let f = |v: f64| {
        if v > 0.008_856 {
            v.cbrt()
        } else {
            7.787 * v + 16.0 / 116.0
        }
    };
    let x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.950_47);
    let y = f(0.2126 * r + 0.7152 * g + 0.0722 * b);
    let z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.088_83);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

impl Material {
    /// Makes it shine as a finish does, when `name` is the id of one. The colour stays.
    pub(crate) fn finished(mut self, name: &str) -> Self {
        if let Some(finish) = finish(name) {
            finish.id.clone_into(&mut self.name);
            self.metallic = finish.metallic;
            self.roughness = finish.roughness;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn of(color: [u8; 3]) -> &'static str {
        suggest(rgb(color), false).id
    }

    /// PV-REFINE-1.1
    #[test]
    fn finishes_have_ids_and_colours_of_their_own() {
        let ids: BTreeSet<&str> = FINISHES.iter().map(|f| f.id).collect();
        assert_eq!(ids.len(), FINISHES.len());
        let colors: BTreeSet<[u8; 3]> = (FINISHES.iter())
            .map(|f| [f.color.r, f.color.g, f.color.b])
            .collect();
        assert_eq!(colors.len(), FINISHES.len());
    }

    /// PV-REFINE-1.6
    #[test]
    fn matte_tin_is_the_least_shiny_metal() {
        let tin = finish("matte-tin").expect("in the library");
        assert_eq!((tin.name, tin.kind), ("Matte tin", FinishKind::Metal));
        for f in FINISHES.iter().filter(|f| f.kind == FinishKind::Metal) {
            assert!(f.id == tin.id || f.roughness < tin.roughness, "{}", f.id);
        }
        assert_eq!(of([tin.color.r, tin.color.g, tin.color.b]), "metal");
    }

    /// PV-REFINE-1.2: grays from CAD programs, KiCad's pins, and light ones that lean to blue.
    #[test]
    fn grays_become_shiny_metal() {
        for gray in [
            [0xc0, 0xc0, 0xc0],
            [0x80, 0x80, 0x80],
            [0x5a, 0x5a, 0x5a],
            [0xd2, 0xd1, 0xc7],
            [0xaa, 0xb2, 0xc4],
            [0xca, 0xd1, 0xee],
            [0xe5, 0xe5, 0xe5],
        ] {
            assert_eq!(of(gray), "metal", "{gray:x?}");
        }
    }

    /// PV-REFINE-1.3
    #[test]
    fn orange_tones_become_gold() {
        for gold in [
            [0xff, 0xcf, 0x80],
            [0xdb, 0xbc, 0x7e],
            [0xe6, 0xb7, 0x54],
            [0xff, 0xa5, 0x00],
            [0xff, 0x80, 0x00],
            [0xc5, 0x76, 0x40],
            [0xd4, 0xaf, 0x37],
        ] {
            assert_eq!(of(gold), "gold", "{gold:x?}");
        }
    }

    /// PV-REFINE-1.4
    #[test]
    fn other_colours_become_the_nearest_plastic() {
        for (color, id) in [
            ([0x00, 0x00, 0x00], "plastic-jet-black"),
            ([0x26, 0x25, 0x25], "plastic-signal-black"),
            ([0x40, 0x40, 0x40], "plastic-anthracite-gray"),
            ([0xff, 0xff, 0xff], "plastic-traffic-white"),
            ([0xf0, 0xeb, 0xd8], "plastic-natural"),
            ([0xff, 0x00, 0x00], "plastic-luminous-red"),
            ([0xff, 0xff, 0x00], "plastic-luminous-yellow"),
            ([0x3f, 0x5b, 0xff], "plastic-electric-blue"),
            ([0x00, 0x7a, 0x2a], "plastic-pure-green"),
        ] {
            assert_eq!(of(color), id, "{color:x?}");
        }
        for f in FINISHES.iter().filter(|f| f.kind == FinishKind::Plastic) {
            assert_eq!(nearest(lab(f.color)).id, f.id);
        }
    }

    /// PV-REFINE-1.5
    #[test]
    fn a_clear_gray_is_no_metal() {
        assert_eq!(
            suggest(rgb([0xc5, 0xc7, 0xc4]), true).kind,
            FinishKind::Plastic
        );
    }
}
