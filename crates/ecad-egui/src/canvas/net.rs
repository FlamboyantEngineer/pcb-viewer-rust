//! Net highlighting: the highlighted nets keep their own layer colours and everything else
//! fades towards the background. Each layer's artwork is split once per set of nets into
//! the nets' coat and the rest, so switching nets re-tessellates only the layers the new
//! nets are on, and clearing the highlight draws the unsplit meshes again.

use std::collections::{BTreeSet, HashMap};

use ecad_draw::DrawLayer;
use ecad_draw::tess::Mesh2;
use egui::Color32;

use super::{Tess, tessellate};

/// How bright the artwork that is not on the highlighted net stays, by default.
pub const NET_DIM: f32 = 0.5;

/// How board layers are layered and faded. Copper is the only ink drawn as one coat per
/// layer, so it is the only ink that can be made see-through without showing joins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerStyle {
    /// Opacity of every copper layer at all times (1 = opaque), so copper beneath shows
    /// through.
    pub copper_opacity: f32,
    /// Brightness kept by artwork that is not on a highlighted net (1 = unchanged).
    pub others_brightness: f32,
    /// Opacity multiplier of artwork that is not on a highlighted net, on every layer drawn
    /// as one coat (copper, mask, paste), so a net on a layer beneath shows through.
    pub others_opacity: f32,
    /// Draw the highlighted nets' copper above every other layer (drill holes excepted).
    pub nets_on_top: bool,
}

impl Default for LayerStyle {
    fn default() -> Self {
        Self {
            copper_opacity: 0.8,
            others_brightness: NET_DIM,
            others_opacity: 0.5,
            nets_on_top: true,
        }
    }
}

impl std::hash::Hash for LayerStyle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for v in [
            self.copper_opacity,
            self.others_brightness,
            self.others_opacity,
        ] {
            v.to_bits().hash(state);
        }
        self.nets_on_top.hash(state);
    }
}

/// Net sets whose split meshes a layer keeps, so switching back and forth stays cheap.
const KEPT_NETS: usize = 8;

/// The colour change applied to one coat of artwork.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Tint {
    /// Opacity multiplier (the active-layer fade).
    pub alpha: f32,
    /// Background to fade towards, and the share of the ink's own colour kept.
    pub dim: Option<(Color32, f32)>,
}

impl From<f32> for Tint {
    fn from(alpha: f32) -> Self {
        Self { alpha, dim: None }
    }
}

impl Tint {
    pub(super) fn is_identity(self) -> bool {
        self.dim.is_none() && self.alpha.to_bits() == 1.0_f32.to_bits()
    }

    /// `c` (premultiplied) with this tint applied. Dimming mixes the colour towards the
    /// background at the ink's own coverage, so translucent ink stays as translucent.
    pub(super) fn apply(self, c: Color32) -> Color32 {
        let c = match self.dim {
            Some((bg, keep)) => {
                let a = f32::from(c.a()) / 255.0;
                let mix = |ink: u8, back: u8| {
                    (f32::from(ink) * keep + f32::from(back) * a * (1.0 - keep))
                        .round()
                        .min(f32::from(c.a())) as u8
                };
                Color32::from_rgba_premultiplied(
                    mix(c.r(), bg.r()),
                    mix(c.g(), bg.g()),
                    mix(c.b(), bg.b()),
                    c.a(),
                )
            }
            None => c,
        };
        if self.alpha.to_bits() == 1.0_f32.to_bits() {
            c
        } else {
            c.gamma_multiply(self.alpha)
        }
    }

    /// The tint of an image's texture multiplier: images have no colour of their own to
    /// mix with the background, so dimming scales their brightness.
    pub(super) fn image(self) -> Color32 {
        let c = if let Some((_, keep)) = self.dim {
            Color32::from_gray((255.0 * keep).round() as u8)
        } else {
            Color32::WHITE
        };
        c.gamma_multiply(self.alpha)
    }
}

/// One layer's artwork split for one set of nets.
pub(super) struct NetSplit {
    /// Everything else, without the net's area; `None` reuses the layer's whole mesh
    /// beneath the net (opaque layers drawn item by item).
    pub rest: Option<Tess>,
    /// The nets' own artwork, in their own colours.
    pub net: Tess,
}

/// Split meshes of one layer, by net set; `None` when the layer has nothing on those nets.
#[derive(Default)]
pub(super) struct NetCache(HashMap<BTreeSet<usize>, Option<NetSplit>>);

impl NetCache {
    pub(super) fn get(&self, nets: &BTreeSet<usize>) -> Option<&NetSplit> {
        self.0.get(nets).and_then(Option::as_ref)
    }

    pub(super) fn has(&self, nets: &BTreeSet<usize>) -> bool {
        self.0.contains_key(nets)
    }

    pub(super) fn insert(&mut self, net: BTreeSet<usize>, split: Option<NetSplit>) {
        if self.0.len() >= KEPT_NETS {
            self.0.clear();
        }
        self.0.insert(net, split);
    }
}

/// Splits `layer` for `nets`. A layer merged into one coat is cut in two coats that do not
/// overlap; other layers draw the nets' items again over the whole mesh.
pub(super) fn split(layer: &DrawLayer, nets: &BTreeSet<usize>) -> Option<NetSplit> {
    let on = |it: &ecad_draw::Item| !it.clear && it.net.is_some_and(|n| nets.contains(&n));
    if !layer.items.iter().any(on) {
        return None;
    }
    if layer.needs_coverage_mesh() {
        let [rest, net] = Mesh2::board_layer_split(layer, on);
        Some(NetSplit {
            rest: Some(rest.into()),
            net: net.into(),
        })
    } else {
        let net = tessellate(
            layer,
            layer
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| on(it))
                .map(|(i, it)| (i, it.color.unwrap_or(layer.color))),
        );
        Some(NetSplit {
            rest: None,
            net: net.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{DrawingView, Highlight, c32};
    use ecad_draw::board::{BoardOptions, board_drawing};
    use ecad_model::Board;
    use ecad_model::board::{Drill, Pad, PadShape, Track, Zone};
    use ecad_model::geometry::{Contour, Point, Polygon, Shape as Path, Size, mm};
    use ecad_model::layer::{Layer, LayerSpan, Side};
    use egui::{Rect, Shape, Vec2, pos2};
    use std::collections::HashSet;
    use std::sync::Arc;

    fn p(x: f64, y: f64) -> Point {
        Point::new(mm(x), mm(y))
    }

    fn track(layer: Layer, a: Point, b: Point, net: usize) -> Track {
        Track {
            layer,
            width: mm(0.5),
            shape: Path::Line { start: a, end: b },
            net: Some(net),
            component: None,
        }
    }

    /// Net 0 runs on both copper layers through a plated pad; net 1 is a top pour that
    /// overlaps net 0's top track; net 2 is a lone top track.
    fn board() -> (Board, [usize; 3]) {
        let mut b = Board {
            copper_layer_count: 2,
            outlines: vec![Contour::rect(p(-6.0, -6.0), p(16.0, 16.0))],
            ..Board::default()
        };
        let nets = [b.intern_net("A"), b.intern_net("B"), b.intern_net("C")];
        b.tracks
            .push(track(Layer::TOP_COPPER, p(0.0, 0.0), p(10.0, 0.0), nets[0]));
        b.tracks.push(track(
            Layer::BOTTOM_COPPER,
            p(0.0, 0.0),
            p(0.0, 10.0),
            nets[0],
        ));
        b.tracks.push(track(
            Layer::TOP_COPPER,
            p(5.0, 12.0),
            p(12.0, 12.0),
            nets[2],
        ));
        b.pads.push(Pad {
            shape: PadShape::Circle,
            position: p(0.0, 0.0),
            size: Size::new(mm(1.6), mm(1.6)),
            copper: Some(LayerSpan::THROUGH),
            drill: Some(Drill {
                diameter: mm(0.8),
                plated: true,
                ..Drill::default()
            }),
            net: Some(nets[0]),
            ..Pad::default()
        });
        let pour = Contour::rect(p(4.0, -3.0), p(14.0, 3.0));
        b.zones.push(Zone {
            layer: Layer::TOP_COPPER,
            net: Some(nets[1]),
            outline: pour.clone(),
            holes: Vec::new(),
            fill: vec![Polygon::simple(pour)],
            priority: 0,
            keepout: None,
            component: None,
            name: None,
        });
        (b, nets)
    }

    fn view(side: Side) -> (DrawingView, [usize; 3]) {
        let (b, nets) = board();
        let d = board_drawing(
            &b,
            &BoardOptions {
                side,
                ..BoardOptions::default()
            },
        );
        (DrawingView::new(Arc::new(d)), nets)
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(400.0))
    }

    fn shapes(v: &mut DrawingView, h: &Highlight) -> Vec<Shape> {
        let mut out = Vec::new();
        egui::__run_test_ui(|ui| {
            let frame = v.drawing().frame;
            v.camera.fit(rect(), &frame);
            out = v.build_shapes(ui, rect(), h);
        });
        out
    }

    fn colours(shapes: &[Shape]) -> HashSet<Color32> {
        shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Mesh(m) => Some(m.vertices.iter().map(|v| v.color)),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn one(n: usize) -> BTreeSet<usize> {
        BTreeSet::from([n])
    }

    fn net(n: usize) -> Highlight {
        nets_of(&[n])
    }

    fn nets_of(n: &[usize]) -> Highlight {
        Highlight {
            nets: n.iter().copied().collect(),
            dim_others: true,
            ..Highlight::default()
        }
    }

    /// The colour a highlighted net keeps on copper layer `key` (no active layer).
    fn layer_colour(v: &DrawingView, key: &str) -> Color32 {
        Tint::from(v.style.copper_opacity).apply(c32(v.drawing().layer(key).unwrap().color))
    }

    fn area(t: &Tess) -> f64 {
        let m = &t.mesh;
        m.indices
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| m.positions[t[k] as usize].map(f64::from));
                ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
            })
            .sum()
    }

    /// The colour of other nets' copper on layer `key` while a net is highlighted.
    fn dimmed(v: &DrawingView, key: &str) -> Color32 {
        Tint {
            alpha: v.style.copper_opacity * v.style.others_opacity,
            dim: Some((c32(v.drawing().background), v.style.others_brightness)),
        }
        .apply(c32(v.drawing().layer(key).unwrap().color))
    }

    #[test]
    fn multilayer_net_keeps_its_colours_on_every_layer_from_either_side() {
        for side in [Side::Top, Side::Bottom] {
            let (mut v, nets) = view(side);
            let top = layer_colour(&v, "top_copper");
            let bottom = layer_colour(&v, "bottom_copper");
            let plain = colours(&shapes(&mut v, &Highlight::default()));
            assert!(plain.contains(&top) && plain.contains(&bottom));

            let lit = colours(&shapes(&mut v, &net(nets[0])));
            assert!(
                lit.contains(&top),
                "{side:?}: top copper of the net keeps its colour"
            );
            assert!(
                lit.contains(&bottom),
                "{side:?}: bottom copper keeps its colour"
            );
            assert!(
                lit.contains(&dimmed(&v, "top_copper")),
                "{side:?}: the pour is dimmed"
            );

            // Net 2 is only on top: nothing on the bottom keeps full colour.
            let lit = colours(&shapes(&mut v, &net(nets[2])));
            assert!(lit.contains(&top));
            assert!(!lit.contains(&bottom));
            assert!(lit.contains(&dimmed(&v, "bottom_copper")));

            // Hidden layers stay hidden.
            v.visible.insert("bottom_copper".into(), false);
            let lit = colours(&shapes(&mut v, &net(nets[0])));
            assert!(!lit.contains(&bottom) && !lit.contains(&dimmed(&v, "bottom_copper")));
        }
    }

    #[test]
    fn through_hole_pad_is_split_out_on_every_copper_layer() {
        let (mut v, nets) = view(Side::Top);
        shapes(&mut v, &net(nets[0]));
        for key in ["top_copper", "bottom_copper"] {
            let i = v
                .drawing()
                .layers
                .iter()
                .position(|l| l.key == key)
                .unwrap();
            let split = v.meshes[i]
                .as_ref()
                .unwrap()
                .nets
                .get(&one(nets[0]))
                .unwrap();
            assert!(
                area(&split.net) > 1.5,
                "{key}: pad land drawn in the net's coat"
            );
        }
        // Net 1 (the pour) is not on the bottom.
        shapes(&mut v, &net(nets[1]));
        let i = v
            .drawing()
            .layers
            .iter()
            .position(|l| l.key == "bottom_copper")
            .unwrap();
        let m = v.meshes[i].as_ref().unwrap();
        assert!(m.nets.has(&one(nets[1])) && m.nets.get(&one(nets[1])).is_none());
    }

    #[test]
    fn overlapping_copper_is_split_without_double_coverage() {
        let (mut v, nets) = view(Side::Top);
        shapes(&mut v, &net(nets[0]));
        let i = v
            .drawing()
            .layers
            .iter()
            .position(|l| l.key == "top_copper")
            .unwrap();
        let m = v.meshes[i].as_ref().unwrap();
        let split = m.nets.get(&one(nets[0])).unwrap();
        let (whole, rest, lit) = (
            area(&m.mesh),
            area(split.rest.as_ref().unwrap()),
            area(&split.net),
        );
        assert!(lit > 4.0, "net track and pad land: {lit}");
        assert!(
            (rest + lit - whole).abs() < 1e-2 * whole,
            "{rest} + {lit} != {whole}"
        );
        // The net's coat is drawn above the dimmed rest of its layer.
        let shapes = shapes(&mut v, &net(nets[0]));
        let top = layer_colour(&v, "top_copper");
        let at = |c: Color32| {
            shapes.iter().position(|s| {
                matches!(s, Shape::Mesh(m) if m.vertices.iter().all(|v| v.color == c) && !m.vertices.is_empty())
            })
        };
        assert!(at(dimmed(&v, "top_copper")).unwrap() < at(top).unwrap());
    }

    #[test]
    fn switching_nets_reuses_layer_meshes_and_clearing_restores_the_plain_view() {
        let (mut v, nets) = view(Side::Top);
        let plain = shapes(&mut v, &Highlight::default());
        let base: Vec<usize> = v
            .meshes
            .iter()
            .map(|m| {
                m.as_ref()
                    .map_or(0, |m| m.mesh.mesh.indices.as_ptr() as usize)
            })
            .collect();
        let none = Highlight::default();
        let mut keys = HashSet::new();
        egui::__run_test_ui(|ui| {
            for h in [&none, &net(nets[0]), &net(nets[1])] {
                keys.insert(v.view_key(ui, rect(), h));
            }
        });
        assert_eq!(keys.len(), 3, "each net is its own artwork");
        let first = shapes(&mut v, &net(nets[0]));
        shapes(&mut v, &net(nets[1]));
        // Both nets stay split; the plain meshes were not rebuilt.
        for m in v.meshes.iter().flatten() {
            assert!(m.nets.has(&one(nets[0])) && m.nets.has(&one(nets[1])));
        }
        let after: Vec<usize> = v
            .meshes
            .iter()
            .map(|m| {
                m.as_ref()
                    .map_or(0, |m| m.mesh.mesh.indices.as_ptr() as usize)
            })
            .collect();
        assert_eq!(base, after);
        assert_eq!(first, shapes(&mut v, &net(nets[0])));
        assert_eq!(plain, shapes(&mut v, &Highlight::default()));
    }

    #[test]
    fn several_nets_are_highlighted_together() {
        let (mut v, nets) = view(Side::Top);
        let top = layer_colour(&v, "top_copper");
        let bottom = layer_colour(&v, "bottom_copper");
        let i = v
            .drawing()
            .layers
            .iter()
            .position(|l| l.key == "top_copper")
            .unwrap();
        let lit_area = |v: &DrawingView, set: &BTreeSet<usize>| {
            area(&v.meshes[i].as_ref().unwrap().nets.get(set).unwrap().net)
        };
        shapes(&mut v, &net(nets[0]));
        shapes(&mut v, &net(nets[2]));
        let (a, c) = (lit_area(&v, &one(nets[0])), lit_area(&v, &one(nets[2])));
        // Both nets in their own colours, on top and bottom, and the pour still dimmed.
        let both = nets_of(&[nets[0], nets[2]]);
        let lit = colours(&shapes(&mut v, &both));
        assert!(lit.contains(&top) && lit.contains(&bottom));
        assert!(lit.contains(&dimmed(&v, "top_copper")));
        let set: BTreeSet<usize> = both.nets.clone();
        assert!((lit_area(&v, &set) - (a + c)).abs() < 1e-2 * (a + c));
        // A set is its own artwork: adding a net to the set redraws.
        egui::__run_test_ui(|ui| {
            assert_ne!(
                v.view_key(ui, rect(), &net(nets[0])),
                v.view_key(ui, rect(), &both)
            );
        });
        // All three nets: nothing on the board is dimmed except unconnected artwork.
        let all = colours(&shapes(&mut v, &nets_of(&nets)));
        assert!(all.contains(&top) && !all.contains(&dimmed(&v, "top_copper")));
    }

    #[test]
    fn net_highlight_paints_no_overlay_but_keeps_selection_feedback() {
        let (mut v, nets) = view(Side::Top);
        egui::__run_test_ui(|ui| {
            let r = rect();
            let mut h = net(nets[0]);
            let key = v.view_key(ui, r, &h);
            v.paint_feedback(ui.painter(), r, key, &h, None);
            assert!(v.highlight_cache.is_none(), "no orange net overlay");
            h.selected.insert(ecad_draw::Owner::Pad(0));
            v.paint_feedback(ui.painter(), r, key, &h, None);
            assert!(
                v.highlight_cache
                    .as_ref()
                    .is_some_and(|(_, s)| !s.is_empty())
            );
        });
    }

    #[test]
    fn dimming_keeps_thirty_percent_of_the_ink_over_the_background() {
        let tint = Tint {
            alpha: 1.0,
            dim: Some((Color32::BLACK, 0.3)),
        };
        let c = tint.apply(Color32::from_rgb(200, 100, 0));
        assert_eq!((c.r(), c.g(), c.b(), c.a()), (60, 30, 0, 255));
        let light = Tint {
            alpha: 1.0,
            dim: Some((Color32::WHITE, 0.3)),
        };
        let c = light.apply(Color32::from_rgb(0, 0, 0));
        assert_eq!((c.r(), c.a()), (179, 255));
        // Translucent ink keeps its coverage.
        let c = tint.apply(Color32::from_rgba_unmultiplied(200, 100, 0, 128));
        assert_eq!(c.a(), 128);
        assert!(Tint::from(1.0).is_identity());
    }
}
