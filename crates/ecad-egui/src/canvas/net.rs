//! Net highlighting: the highlighted nets keep their own layer colours and everything else
//! fades towards the background. The whole layer is drawn dimmed, and each highlighted
//! net's own artwork on the layer (its coat) is drawn again over it in full colour. A coat
//! is tessellated from that net's items only, once per net and layer, so highlighting a
//! net costs what the net's copper costs, not what the layer costs, and a set of nets
//! (a multi-selection) reuses the coats of its nets.

use std::collections::{BTreeSet, HashMap};

use ecad_draw::tess::Mesh2;
use ecad_draw::{Bounds, DrawLayer};
use egui::Color32;

use super::{Tess, tessellate};

/// How bright the artwork that is not on the highlighted net stays, by default.
pub const NET_DIM: f32 = 0.5;

/// How board layers are layered and faded. Copper is the only ink drawn as one coat per
/// layer, so it is the only ink that can be made see-through without showing joins.
///
/// With the feature `serde` a field that is missing in a saved style has its default.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default, rename_all = "camelCase"))]
pub struct LayerStyle {
    /// Opacity of every copper layer at all times (1 = opaque), so copper beneath shows
    /// through.
    pub copper_opacity: f32,
    /// Brightness kept by artwork that is not on a highlighted net (1 = unchanged).
    pub others_brightness: f32,
    /// Opacity multiplier of artwork that is not on a highlighted net, on every layer drawn
    /// as one coat (copper, and other layers when they are translucent or have cut-outs;
    /// opaque mask and paste are only darkened), so a net on a layer beneath shows through.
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

/// Nets whose coats a layer keeps beyond the highlighted ones, so switching back and forth
/// stays cheap.
const KEPT_NETS: usize = 32;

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

/// One layer's net coats by net; `None` when the layer has nothing on that net.
#[derive(Default)]
pub(super) struct NetCache(HashMap<usize, Option<Tess>>);

impl NetCache {
    /// The coat of `net`, when it has been made and the net has artwork on the layer.
    pub(super) fn get(&self, net: usize) -> Option<&Tess> {
        self.0.get(&net).and_then(Option::as_ref)
    }

    pub(super) fn has(&self, net: usize) -> bool {
        self.0.contains_key(&net)
    }

    /// Adds coats made for `nets` (the highlighted set). Past [`KEPT_NETS`] coats, the
    /// coats of nets outside the set are dropped first.
    pub(super) fn insert(
        &mut self,
        nets: &BTreeSet<usize>,
        coats: impl IntoIterator<Item = (usize, Option<Tess>)>,
    ) {
        let coats: Vec<_> = coats.into_iter().collect();
        if self.0.len() + coats.len() > KEPT_NETS {
            self.0.retain(|n, _| nets.contains(n));
        }
        self.0.extend(coats);
    }
}

/// The coats of `nets` on `layer`: each net's items, in their own colours. A layer drawn
/// as one coat gets each net's coat as one coat too, with the clear items that follow the
/// net's items (antipads, knockouts) still erasing it; the rest of the layer is not
/// tessellated again.
pub(super) fn coats(layer: &DrawLayer, nets: &[usize]) -> Vec<(usize, Option<Tess>)> {
    let mut on: HashMap<usize, Vec<usize>> = nets.iter().map(|&n| (n, Vec::new())).collect();
    let mut clears = Vec::new();
    for (i, it) in layer.items.iter().enumerate() {
        if it.clear {
            clears.push((i, it.bounds()));
        } else if let Some(list) = it.net.and_then(|n| on.get_mut(&n)) {
            list.push(i);
        }
    }
    let planar = layer.needs_coverage_mesh();
    nets.iter()
        .map(|&n| {
            let items = &on[&n];
            let coat = (!items.is_empty()).then(|| {
                if planar {
                    Mesh2::board_layer(&net_layer(layer, items, &clears)).into()
                } else {
                    tessellate(
                        layer,
                        items
                            .iter()
                            .map(|&i| (i, layer.items[i].color.unwrap_or(layer.color))),
                    )
                    .into()
                }
            });
            (n, coat)
        })
        .collect()
}

/// `layer` with only the items at `on` (ascending), and the clear items after the first
/// of them that can touch them, in drawing order.
pub(super) fn net_layer(layer: &DrawLayer, on: &[usize], clears: &[(usize, Bounds)]) -> DrawLayer {
    let mut out = DrawLayer {
        items: Vec::new(),
        key: layer.key.clone(),
        name: layer.name.clone(),
        kind: layer.kind,
        color: layer.color,
        visible: layer.visible,
        grid_pitch: None,
    };
    // Merge the net's items with the clear operations in file order. Avoid
    // rescanning every other net's copper once per selected net.
    let Some(&first) = on.first() else { return out };
    let mut cuts = clears.partition_point(|&(i, _)| i < first);
    let mut drawn = Bounds::EMPTY;
    for (k, &i) in on.iter().enumerate() {
        let it = &layer.items[i];
        out.items.push(it.clone());
        if cuts == clears.len() {
            continue;
        }
        drawn.union(&it.bounds());
        let next = on.get(k + 1).copied().unwrap_or(layer.items.len());
        while let Some(&(cut, bounds)) = clears.get(cuts)
            && cut < next
        {
            if bounds.intersects(&drawn) {
                out.items.push(layer.items[cut].clone());
            }
            cuts += 1;
        }
    }
    out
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
            dim: Some((c32(v.drawing().fade_color()), v.style.others_brightness)),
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
            let coat = v.meshes[i].as_ref().unwrap().nets.get(nets[0]).unwrap();
            assert!(area(coat) > 1.5, "{key}: pad land drawn in the net's coat");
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
        assert!(m.nets.has(nets[1]) && m.nets.get(nets[1]).is_none());
    }

    /// DR-2: a net's coat is its own copper only, made without tessellating the rest of
    /// the layer again, and drawn over the whole layer dimmed.
    #[test]
    fn a_net_coat_is_the_nets_copper_over_the_dimmed_layer() {
        let (mut v, nets) = view(Side::Top);
        shapes(&mut v, &Highlight::default());
        let i = v
            .drawing()
            .layers
            .iter()
            .position(|l| l.key == "top_copper")
            .unwrap();
        let base = v.meshes[i].as_ref().unwrap().batches[0]
            .mesh
            .mesh
            .indices
            .as_ptr();
        shapes(&mut v, &net(nets[0]));
        let m = v.meshes[i].as_ref().unwrap();
        assert_eq!(
            base,
            m.batches[0].mesh.mesh.indices.as_ptr(),
            "layer mesh reused"
        );
        let (whole, lit) = (area(&m.batches[0].mesh), area(m.nets.get(nets[0]).unwrap()));
        // The 10 x 0.5 mm track with round ends, plus the part of the 1.6 mm pad land
        // beside it: the pour it runs under is not in the coat.
        assert!(
            lit > 5.19 && lit < 5.2 + 2.02,
            "net track and pad land: {lit}"
        );
        assert!(whole > 60.0 + lit - 3.0, "{whole}");
        // The net's coat is drawn above the dimmed layer.
        let shapes = shapes(&mut v, &net(nets[0]));
        let top = layer_colour(&v, "top_copper");
        let at = |c: Color32| {
            shapes.iter().position(|s| {
                matches!(s, Shape::Mesh(m) if m.vertices.iter().all(|v| v.color == c) && !m.vertices.is_empty())
            })
        };
        assert!(at(dimmed(&v, "top_copper")).unwrap() < at(top).unwrap());
    }

    /// Clear items erase a net's coat as they erase the layer: only what was drawn before
    /// them, on a layer drawn as one coat (a negative plane's antipads, knockouts).
    #[test]
    fn clear_items_erase_a_nets_coat_on_a_one_coat_layer() {
        use ecad_draw::{Item, LayerKind, Prim, Rgba};
        let square = |x: f32| Prim::Fill {
            rings: vec![vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 4.0], [x, 4.0]]],
        };
        let hole = |x: f32| {
            let mut it = Item::new(Prim::Circle {
                center: [x + 2.0, 2.0],
                radius: 1.0,
                width: 0.0,
            });
            it.clear = true;
            it
        };
        let mut l = DrawLayer::new(
            "in1",
            "In1",
            LayerKind::Copper,
            Rgba::hex(0x00c0_8040),
            true,
        );
        // Net 7 drawn, then a void in it; a void in net 8's place before net 8 is drawn.
        l.items.push(Item::new(square(0.0)).net(Some(7)));
        l.items.push(hole(0.0));
        l.items.push(hole(10.0));
        l.items.push(Item::new(square(10.0)).net(Some(8)));
        let coats = coats(&l, &[7, 8, 9]);
        let a = |k: usize| coats[k].1.as_ref().map(area);
        let disc = std::f64::consts::PI;
        assert!((a(0).unwrap() - (16.0 - disc)).abs() < 0.1, "{:?}", a(0));
        assert!((a(1).unwrap() - 16.0).abs() < 1e-3, "{:?}", a(1));
        assert!(a(2).is_none(), "net 9 is not on the layer");
        // The net 7 coat does not carry net 8's void with it.
        let clears = [(1, l.items[1].bounds()), (2, l.items[2].bounds())];
        assert_eq!(net_layer(&l, &[0], &clears).items.len(), 2);
        // A later positive on the same net must fill the earlier cutout again.
        l.items.push(Item::new(square(0.0)).net(Some(7)));
        let filled = super::coats(&l, &[7]);
        assert!((area(filled[0].1.as_ref().unwrap()) - 16.0).abs() < 1e-3);
    }

    #[test]
    fn a_hidden_prepared_layer_waits_until_reshown_to_build_new_net_coats() {
        let (mut v, nets) = view(Side::Top);
        let key = "bottom_copper";
        let index = v.drawing.layers.iter().position(|l| l.key == key).unwrap();
        v.visible.insert(key.into(), true);
        shapes(&mut v, &Highlight::default());
        v.visible.insert(key.into(), false);
        shapes(&mut v, &net(nets[0]));
        assert!(!v.meshes[index].as_ref().unwrap().nets.has(nets[0]));
        v.visible.insert(key.into(), true);
        shapes(&mut v, &net(nets[0]));
        assert!(
            v.meshes[index]
                .as_ref()
                .unwrap()
                .nets
                .get(nets[0])
                .is_some()
        );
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
                    .map_or(0, |m| m.batches[0].mesh.mesh.indices.as_ptr() as usize)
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
        // Both nets keep their coats; the plain meshes were not rebuilt.
        for m in v.meshes.iter().flatten() {
            assert!(m.nets.has(nets[0]) && m.nets.has(nets[1]));
        }
        let after: Vec<usize> = v
            .meshes
            .iter()
            .map(|m| {
                m.as_ref()
                    .map_or(0, |m| m.batches[0].mesh.mesh.indices.as_ptr() as usize)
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
        let coat = |v: &DrawingView, n: usize| {
            let t = v.meshes[i].as_ref().unwrap().nets.get(n).unwrap();
            (t.mesh.indices.as_ptr(), area(t))
        };
        shapes(&mut v, &net(nets[0]));
        shapes(&mut v, &net(nets[2]));
        let (a, c) = (coat(&v, nets[0]), coat(&v, nets[2]));
        // Both nets in their own colours, on top and bottom, and the pour still dimmed.
        let both = nets_of(&[nets[0], nets[2]]);
        let lit = colours(&shapes(&mut v, &both));
        assert!(lit.contains(&top) && lit.contains(&bottom));
        assert!(lit.contains(&dimmed(&v, "top_copper")));
        // DR-2: the set is drawn with the coats each net already had.
        assert_eq!((coat(&v, nets[0]), coat(&v, nets[2])), (a, c));
        // A set is its own artwork: adding a net to the set redraws.
        egui::__run_test_ui(|ui| {
            assert_ne!(
                v.view_key(ui, rect(), &net(nets[0])),
                v.view_key(ui, rect(), &both)
            );
        });
        // All three nets: their coats cover the whole dimmed layer beneath.
        let all = colours(&shapes(&mut v, &nets_of(&nets)));
        assert!(all.contains(&top));
        let m = v.meshes[i].as_ref().unwrap();
        let lit: f64 = nets.iter().map(|&n| area(m.nets.get(n).unwrap())).sum();
        assert!(
            lit >= area(&m.batches[0].mesh) - 1e-3,
            "{lit} < {}",
            area(&m.batches[0].mesh)
        );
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
    fn the_cache_drops_other_nets_first_when_full() {
        let mut c = NetCache::default();
        let set: BTreeSet<usize> = (0..KEPT_NETS).collect();
        c.insert(&set, set.iter().map(|&n| (n, None)));
        let next = BTreeSet::from([0, KEPT_NETS]);
        c.insert(&next, [(KEPT_NETS, None)]);
        assert!(c.has(0) && c.has(KEPT_NETS) && !c.has(1));
        assert_eq!(c.0.len(), 2);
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
