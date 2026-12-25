//! Colours by position, from 0 to 1.

/// A row of colours. Equal steps in position look like equal steps in colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Palette {
    /// Sequential, from dark blue over green to yellow.
    #[default]
    Viridis,
    /// Sequential, from black over purple and orange to pale yellow.
    Magma,
    /// Two hues that meet in a neutral light grey at 0.5: blue below, red above.
    Diverging,
    /// Ends in the colour it starts with, for a phase.
    Cyclic,
}

/// Equal steps through Viridis, linear in sRGB between them. Within 2/255 of the original table.
#[expect(clippy::unreadable_literal, reason = "colours are read as six digits")]
const VIRIDIS: [u32; 33] = [
    0x440154, 0x470d60, 0x48186a, 0x482374, 0x472d7b, 0x453681, 0x424086, 0x3f4989, 0x3b528b,
    0x375a8d, 0x33638d, 0x2f6a8e, 0x2c728e, 0x297a8e, 0x26818e, 0x23898e, 0x21908c, 0x1f988b,
    0x1f9f88, 0x21a685, 0x28ae80, 0x31b57b, 0x3ebc74, 0x4cc26c, 0x5dc963, 0x6ece58, 0x82d34c,
    0x96d83f, 0xabdc32, 0xc0df24, 0xd5e21a, 0xeae51a, 0xfde725,
];

/// Equal steps through Magma, as [`VIRIDIS`].
#[expect(clippy::unreadable_literal, reason = "colours are read as six digits")]
const MAGMA: [u32; 33] = [
    0x000004, 0x030311, 0x0a0822, 0x130d33, 0x1d1146, 0x28115a, 0x36106a, 0x430f76, 0x50127c,
    0x5d177f, 0x691c81, 0x762181, 0x822681, 0x8f2a81, 0x9c2e7f, 0xa9327d, 0xb63779, 0xc33b75,
    0xcf4170, 0xdb486a, 0xe65163, 0xee5c5e, 0xf5695c, 0xf9785d, 0xfb8761, 0xfd9668, 0xfea571,
    0xfeb47b, 0xfec387, 0xfed194, 0xfde0a2, 0xfceeb0, 0xfcfdbf,
];

/// Equal steps through Twilight, as [`VIRIDIS`].
#[expect(clippy::unreadable_literal, reason = "colours are read as six digits")]
const TWILIGHT: [u32; 33] = [
    0xe2d9e2, 0xd6d7dd, 0xc3ced4, 0xabc2cc, 0x94b4c7, 0x81a6c3, 0x7297c1, 0x6886be, 0x6275ba,
    0x5f63b5, 0x5e51ad, 0x5d3da1, 0x592a8f, 0x521b77, 0x45135c, 0x381146, 0x2f1437, 0x3a113a,
    0x4b1342, 0x5f174a, 0x741e4f, 0x872750, 0x983550, 0xa64550, 0xb25652, 0xbb6858, 0xc27c62,
    0xc78f72, 0xcca388, 0xd1b5a2, 0xd8c6bd, 0xded3d5, 0xe2d9e2,
];

impl Palette {
    /// Every palette, for a choice in a user interface.
    pub const ALL: [Self; 4] = [Self::Viridis, Self::Magma, Self::Diverging, Self::Cyclic];

    /// The sRGB colour at a position. Below 0 and not a number count as 0, above 1 as 1.
    #[must_use]
    pub fn color(self, t: f32) -> [u8; 3] {
        let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
        match self {
            Self::Viridis => between(&VIRIDIS, t),
            Self::Magma => between(&MAGMA, t),
            Self::Diverging => diverging(t),
            Self::Cyclic => between(&TWILIGHT, t),
        }
    }

    /// The colours at 0, 1/255 and so on to 1, opaque, as a lookup texture of 256 texels. The
    /// texture coordinate of position `t` is `(t * 255 + 0.5) / 256`. The bytes are sRGB. With
    /// linear filtering the result is within one level of [`Self::color`] when the filter works on
    /// these bytes, as it does for a texture that is not declared as sRGB.
    #[must_use]
    pub fn table(self) -> [[u8; 4]; 256] {
        let mut t = 0.0;
        [(); 256].map(|()| {
            let [r, g, b] = self.color(t / 255.0);
            t += 1.0;
            [r, g, b, 255]
        })
    }
}

fn between(steps: &[u32; 33], t: f32) -> [u8; 3] {
    let x = t * 32.0;
    let i = (x as usize).min(31);
    let part = x - i as f32;
    let (a, b) = (steps[i].to_be_bytes(), steps[i + 1].to_be_bytes());
    std::array::from_fn(|c| {
        let (a, b) = (f32::from(a[c + 1]), f32::from(b[c + 1]));
        (a + (b - a) * part).round() as u8
    })
}

/// Two straight lines in Oklab from one light grey, so both sides darken alike.
fn diverging(t: f32) -> [u8; 3] {
    let side = 2.0 * t - 1.0;
    let far = side.abs();
    let hue = if side < 0.0 { 260.0_f32 } else { 30.0 };
    let (sin, cos) = hue.to_radians().sin_cos();
    let chroma = 0.16 * far;
    oklab_to_srgb(0.95 - 0.5 * far, chroma * cos, chroma * sin)
}

/// The published conversion of Björn Ottosson, with the transfer curve of sRGB.
fn oklab_to_srgb(lightness: f32, a: f32, b: f32) -> [u8; 3] {
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
    .map(|x| {
        let y = if x <= 0.003_130_8 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (y * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lightness, green-red and blue-yellow of Oklab.
    fn oklab(c: [u8; 3]) -> [f32; 3] {
        let [r, g, b] = c.map(|x| {
            let x = f32::from(x) / 255.0;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        [
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        ]
    }

    #[test]
    fn sequential_palettes_only_get_lighter() {
        for p in [Palette::Viridis, Palette::Magma] {
            let light = p.table().map(|[r, g, b, _]| oklab([r, g, b])[0]);
            for (i, w) in light.windows(2).enumerate() {
                // One level of rounding in one channel is worth less than this.
                assert!(w[1] > w[0] - 0.001, "{p:?} at {i}: {w:?}");
            }
            for w in light.iter().step_by(8).collect::<Vec<_>>().windows(2) {
                assert!(w[1] > w[0], "{p:?}: {w:?}");
            }
            assert!(light[255] - light[0] > 0.5);
        }
    }

    #[test]
    fn the_cyclic_palette_closes_without_a_jump() {
        let t = Palette::Cyclic.table();
        assert_eq!(t[0], t[255]);
        for w in t.windows(2) {
            let jump = (0..3).map(|c| w[0][c].abs_diff(w[1][c])).max();
            assert!(jump <= Some(6), "{w:?}");
        }
    }

    #[test]
    fn the_diverging_palette_is_neutral_in_the_middle_and_even_to_both_sides() {
        let p = Palette::Diverging;
        let [r, g, b] = p.color(0.5);
        assert!(r == g && g == b && r > 230, "{:?}", [r, g, b]);
        for i in 0..=50_u8 {
            let d = f32::from(i) / 100.0;
            let (low, high) = (oklab(p.color(0.5 - d)), oklab(p.color(0.5 + d)));
            // Holds only while no channel is cut off at the edge of sRGB.
            let expected = 0.95 - d;
            assert!((low[0] - expected).abs() < 0.004, "{d}: {low:?}");
            assert!((high[0] - expected).abs() < 0.004, "{d}: {high:?}");
            assert!((low[1].hypot(low[2]) - 0.32 * d).abs() < 0.005, "{d}");
            assert!((high[1].hypot(high[2]) - 0.32 * d).abs() < 0.005, "{d}");
        }
        let ([lr, _, lb], [hr, _, hb]) = (p.color(0.0), p.color(1.0));
        assert!(lb > lr && hr > hb);
    }

    #[test]
    fn colors_follow_the_published_tables() {
        for (p, i, expected) in [
            (Palette::Viridis, 0.0, [68, 1, 84]),
            (Palette::Viridis, 255.0, [253, 231, 37]),
            (Palette::Magma, 0.0, [0, 0, 4]),
            (Palette::Magma, 255.0, [252, 253, 191]),
        ] {
            assert_eq!(p.color(i / 255.0), expected);
        }
        for (p, i, expected) in PUBLISHED {
            let got = p.color(i / 255.0);
            for c in 0..3 {
                assert!(got[c].abs_diff(expected[c]) <= 2, "{p:?} {i}: {got:?}");
            }
        }
    }

    /// Entries of the original tables of 256 that lie between the steps kept here.
    const PUBLISHED: [(Palette, f32, [u8; 3]); 6] = [
        (Palette::Viridis, 45.0, [67, 61, 132]),
        (Palette::Viridis, 100.0, [42, 118, 142]),
        (Palette::Viridis, 200.0, [112, 207, 87]),
        (Palette::Magma, 45.0, [49, 17, 101]),
        (Palette::Magma, 100.0, [137, 40, 129]),
        (Palette::Magma, 200.0, [253, 152, 105]),
    ];

    #[test]
    fn a_position_outside_takes_the_nearest_end() {
        for p in Palette::ALL {
            assert_eq!(p.color(-3.0), p.color(0.0));
            assert_eq!(p.color(f32::NAN), p.color(0.0));
            assert_eq!(p.color(f32::INFINITY), p.color(1.0));
            let table = p.table();
            assert!(table.iter().all(|c| c[3] == 255));
            assert_eq!(table[255][..3], p.color(1.0));
        }
    }
}
