//! Colours for heatmaps and dimmed copper.

use ecad_draw::Rgba;

/// Stops of the heat scale, from `t = 0` (red: no margin) to `t = 1` (blue: the scale's
/// distance or more). Beyond the scale stays blue.
pub const HEAT_LEGEND: [(f32, [u8; 3]); 5] = [
    (0.0, [230, 30, 30]),
    (0.25, [255, 140, 0]),
    (0.5, [250, 230, 40]),
    (0.75, [40, 200, 80]),
    (1.0, [40, 110, 255]),
];

/// The heat colour of `value` on a scale from 0 to `scale`.
pub fn heat_color(value: f32, scale: f32) -> [u8; 3] {
    let t = if scale > 0.0 {
        (value / scale).clamp(0.0, 1.0)
    } else {
        1.0
    };
    for w in HEAT_LEGEND.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = (t - t0) / (t1 - t0);
            return [0, 1, 2].map(|i| {
                (f32::from(c0[i]) + (f32::from(c1[i]) - f32::from(c0[i])) * u).round() as u8
            });
        }
    }
    HEAT_LEGEND[HEAT_LEGEND.len() - 1].1
}

/// `c` faded toward `background`: `keep` of the colour stays (0 = background, 1 = as is).
pub(crate) fn fade(c: Rgba, background: Rgba, keep: f32) -> Rgba {
    let [r, g, b, a] = c.0;
    let [br, bg, bb, _] = background.0;
    let mix = |x: u8, y: u8| (f32::from(y) + (f32::from(x) - f32::from(y)) * keep).round() as u8;
    Rgba([mix(r, br), mix(g, bg), mix(b, bb), a])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heat_ends() {
        assert_eq!(heat_color(0.0, 1.0), [230, 30, 30]);
        assert_eq!(heat_color(5.0, 1.0), [40, 110, 255]);
        assert_eq!(heat_color(0.5, 1.0), [250, 230, 40]);
    }
}
