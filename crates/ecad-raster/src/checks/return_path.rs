//! Is a signal routed over its return path? Plane margin on each side of the trace, split
//! and void crossings, and the return vias next to each layer change.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};

use ecad_draw::{
    Bounds, Drawing, Owner, Prim, Pt, dist_to_polyline, flatten_shape, len, point_in_ring, pt,
};
use ecad_model::nets::is_ground;
use ecad_model::{Board, Layer};

use super::axes::Points;
use super::{Canvas, NetRef, distinct, is_unconnected_name, not_checked};
use crate::capture::{check_choice, check_length, check_net_choice, check_nets};
use crate::color::heat_color;
use crate::dist::{Regions, regions};
use crate::frame::board_bounds;
use crate::raster::{
    BoardDrawing, ItemKind, board_mask_in, draw_layer, lands_in, layer_mask_in, net_map_of,
};
use crate::renderer::BoardRenderer;
use crate::{Error, ErrorCode, Frame, FrameSpec, Image, Mask, Result, reference_layers};

/// What to check.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct ReturnPathRequest {
    /// Frame of the measurement and the pictures. Pixel size bounds the precision.
    pub frame: FrameSpec,
    /// Signal nets (indices in `Board::nets`). Required.
    pub nets: BTreeSet<usize>,
    /// Layers whose tracks are checked, in JSON also `layers`. `None`: every copper layer the
    /// nets route on.
    #[cfg_attr(
        feature = "serde",
        serde(alias = "layers", with = "crate::json::chosen_layers")
    )]
    pub signal_layers: Option<Vec<Layer>>,
    /// Reference layers for every signal layer. `None`: [`reference_layers`] of each.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::chosen_layers"))]
    pub reference_layers: Option<Vec<Layer>>,
    /// Nets that carry the return current. `None`: on each reference layer, the nets named
    /// like ground (`GND`, `AGND`, `VSS`, …), unless the layer is poured only with other
    /// nets (a power plane): then those. Return vias are searched on all of them. A net is
    /// never its own reference unless it is named here.
    pub reference_nets: Option<BTreeSet<usize>>,
    /// How far past each trace edge to look for the end of the plane, millimetres. `None`:
    /// five times the widest trace, at least 1 mm. Wider margins are reported as this value
    /// with `capped`.
    pub search_mm: Option<f32>,
    /// Distance shown as full blue in the heatmap. `None`: `search_mm`.
    pub heat_scale_mm: Option<f32>,
    /// Skip the pictures.
    pub no_images: bool,
}

/// The margin on one side of a route.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct SideStats {
    /// Smallest distance from the trace edge to the edge of the plane, over the covered
    /// length; negative where the plane edge runs under the trace. `None` when nothing is
    /// covered.
    pub min_mm: Option<f32>,
    /// Mean of the same distance.
    pub mean_mm: Option<f32>,
    /// Where the smallest margin is, board millimetres.
    pub at: Option<Pt>,
    /// No plane edge was measured on this side: the plane reached past the search distance,
    /// or past the border of the frame (a window), everywhere. `min_mm` is then a lower
    /// bound. When some samples measured an edge, `min_mm` is the smallest of those.
    pub capped: bool,
}

/// Why a stretch of trace has no plane under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
pub enum GapKind {
    /// The trace crosses from one plane piece to another that is not connected to it on
    /// the reference layer, also outside a window: the return current must detour.
    Split,
    /// The trace crosses a hole in the plane (slot, antipads, clearance) and the plane
    /// continues on the other side.
    Void,
    /// The trace starts or ends off the plane.
    EndsOff,
    /// No plane under the whole route, from one pad, via, branch point or end to the next.
    NoPlane,
}

/// A stretch of trace without plane under its centreline.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Gap {
    /// What kind of gap.
    pub kind: GapKind,
    /// First uncovered point.
    pub start: Pt,
    /// Last uncovered point.
    pub end: Pt,
    /// Uncovered length.
    pub length_mm: f32,
}

/// A run of track between branch points, pads or vias of its net, or ends.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Route {
    /// Net.
    pub net: NetRef,
    /// Tracks in order, by index in `Board::tracks`.
    pub tracks: Vec<usize>,
    /// Start point.
    pub start: Pt,
    /// End point.
    pub end: Pt,
    /// Length.
    pub length_mm: f32,
    /// Length with plane under the centreline.
    pub covered_mm: f32,
    /// Length on the net's own pads and vias or outside the frame, left out of the check.
    pub skipped_mm: f32,
    /// Margin on the left, looking from `start` toward `end` on the board seen from above.
    pub left: SideStats,
    /// Margin on the right.
    pub right: SideStats,
    /// Uncovered stretches.
    pub gaps: Vec<Gap>,
}

/// Totals of one net on one layer pair.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct NetSummary {
    /// Net.
    pub net: NetRef,
    /// Routed length on the signal layer.
    pub length_mm: f32,
    /// Share of the checked length (off its own pads, inside the frame) with plane under
    /// it, 0 to 100.
    pub covered_pct: f32,
    /// Smallest left margin of its routes. As in [`SideStats::min_mm`], a margin up to a
    /// plane edge counts before one that is only a lower bound.
    pub min_left_mm: Option<f32>,
    /// No route measured a plane edge on its left: `min_left_mm` is a lower bound.
    #[cfg_attr(feature = "serde", serde(default))]
    pub left_capped: bool,
    /// Smallest right margin of its routes, chosen like `min_left_mm`.
    pub min_right_mm: Option<f32>,
    /// No route measured a plane edge on its right: `min_right_mm` is a lower bound.
    #[cfg_attr(feature = "serde", serde(default))]
    pub right_capped: bool,
    /// Split crossings.
    pub splits: usize,
    /// Void crossings.
    pub voids: usize,
    /// Stretches that start or end off the plane, or routes with no plane at all.
    pub off_plane: usize,
}

/// Results for one signal layer over one reference layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct LayerPair {
    /// Layer of the tracks.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub signal_layer: Layer,
    /// Layer of the plane.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub reference_layer: Layer,
    /// Nets taken as the plane on that layer: the requested ones, else the ground nets,
    /// unless the layer is poured only with other nets (a power plane): then those. Among
    /// several checked nets, each is measured over these nets without itself.
    pub reference_nets: Vec<NetRef>,
    /// Per net.
    pub nets: Vec<NetSummary>,
    /// Per route.
    pub routes: Vec<Route>,
    /// Index of this pair's picture in [`ReturnPathReport::images`].
    pub image: Option<usize>,
}

/// The nearest return via of a signal via.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct NearestReturn {
    /// Via index in `Board::vias`, or `None` for a plated through-hole pad.
    pub via: Option<usize>,
    /// Pad index in `Board::pads` when it is a pad.
    pub pad: Option<usize>,
    /// Its net.
    pub net: NetRef,
    /// Its centre.
    pub position: Pt,
    /// Centre-to-centre distance.
    pub distance_mm: f32,
}

/// A via of a signal net.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Stitch {
    /// Index in `Board::vias`.
    pub via: usize,
    /// Net.
    pub net: NetRef,
    /// Centre.
    pub position: Pt,
    /// Copper layers on which the net's tracks reach this via.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layers"))]
    pub layers: Vec<Layer>,
    /// The signal changes layer here (tracks on two or more layers).
    pub layer_change: bool,
    /// Closest via or plated hole of a reference net.
    pub nearest_return: Option<NearestReturn>,
}

/// What [`return_path`] found.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
pub struct ReturnPathReport {
    /// Frame of the measurement and the pictures.
    pub frame: Frame,
    /// Nets taken as the return path on any layer, and for the return vias.
    pub reference_nets: Vec<NetRef>,
    /// Search distance past the trace edges.
    pub search_mm: f32,
    /// Heat scale: margin 0 is red, `heat_scale_mm` and more is blue.
    pub heat_scale_mm: f32,
    /// The nets that were asked for and of which nothing was measured: no track of theirs lies on
    /// a checked layer, off their own pads and in the frame. Traces that a file draws as graphics,
    /// as Gerber files do, are no tracks.
    #[cfg_attr(feature = "serde", serde(default))]
    pub not_checked: Vec<NetRef>,
    /// One entry per signal layer and reference layer.
    pub pairs: Vec<LayerPair>,
    /// Every via of the signal nets, layer changes first, farthest return first.
    pub vias: Vec<Stitch>,
    /// Pictures: the plane grey, other copper of the reference layer darker, the signal
    /// nets' own copper light grey, each half of a trace coloured by the margin on its
    /// side ([`crate::HEAT_LEGEND`]), uncovered trace magenta, white rings on split crossings,
    /// yellow rings on void crossings, cyan rings on layer-change vias with a cyan line to
    /// their nearest return via.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub images: Vec<Image>,
}

/// One flattened track, oriented.
#[derive(Clone)]
struct Piece {
    pts: Vec<Pt>,
    width: f32,
    track: usize,
}

/// The tracks of one route in order.
type Chain = Vec<Piece>;

/// The chains of each requested net with tracks on `layer`.
struct Routed {
    layer: Layer,
    nets: Vec<(usize, Vec<Chain>)>,
}

/// Measures, along every track of `request.nets`, how far the reference plane reaches past
/// each edge, where the trace leaves the plane, and how far each signal via is from a
/// return via.
///
/// # Errors
///
/// Fails without signal nets, on an unknown net, a value that cannot be used
/// (`invalid_request`), a frame that cannot be made, or, before anything is drawn, on more layer
/// pairs than the [`Limits`](crate::Limits) allow pictures (not with `no_images`) or pixels.
pub fn return_path(board: &Board, request: &ReturnPathRequest) -> Result<ReturnPathReport> {
    return_path_in(&BoardRenderer::new(board), request)
}

pub(super) fn return_path_in(
    on: &BoardRenderer<'_>,
    request: &ReturnPathRequest,
) -> Result<ReturnPathReport> {
    let board = on.board;
    if request.nets.is_empty() {
        return Err(Error::new(ErrorCode::NoNets, "Name at least one signal net").at("nets"));
    }
    check_nets(board, "nets", &request.nets)?;
    check_net_choice(board, "referenceNets", request.reference_nets.as_ref())?;
    check_choice("signalLayers", request.signal_layers.as_deref())?;
    check_choice("referenceLayers", request.reference_layers.as_deref())?;
    check_length("searchMm", request.search_mm, false)?;
    check_length("heatScaleMm", request.heat_scale_mm, false)?;
    let ground: BTreeSet<usize> = (0..board.nets.len())
        .filter(|&i| is_ground(&board.nets[i].name))
        .collect();
    let frame = on.frame(&request.frame)?;
    let widest = board
        .tracks
        .iter()
        .filter(|t| t.net.is_some_and(|n| request.nets.contains(&n)))
        .map(|t| len(t.width))
        .fold(0.0f32, f32::max);
    let search = request.search_mm.unwrap_or((5.0 * widest).max(1.0));
    let scale = request.heat_scale_mm.unwrap_or(search);
    // The tracks to check by layer and net, so that no net looks at those of the others.
    let mut tracks: HashMap<(Layer, usize), Vec<usize>> = HashMap::new();
    for (i, t) in board.tracks.iter().enumerate() {
        if let Some(n) = t.net.filter(|n| request.nets.contains(n)) {
            tracks.entry((t.layer, n)).or_default().push(i);
        }
    }
    let signal_layers: Vec<Layer> = if let Some(l) = &request.signal_layers {
        distinct(l.clone())
    } else {
        let routed: BTreeSet<Layer> = tracks.keys().map(|k| k.0).collect();
        let mut l = board.copper_layers();
        l.retain(|l| routed.contains(l));
        l
    };
    // Layer pairs and the return nets of each.
    let mut plan = Vec::new();
    for &sl in &signal_layers {
        let refs = distinct(
            request
                .reference_layers
                .clone()
                .unwrap_or_else(|| reference_layers(board, sl)),
        );
        for rl in refs.into_iter().filter(|r| *r != sl) {
            let refs = if let Some(n) = &request.reference_nets {
                References::given(n)
            } else {
                let pours = pours(board, rl)
                    .filter(|&n| !is_unconnected_name(&crate::net_name(board, n)))
                    .collect();
                let mut routed: Vec<usize> = request
                    .nets
                    .iter()
                    .copied()
                    .filter(|n| tracks.contains_key(&(sl, *n)))
                    .collect();
                if routed.is_empty() {
                    routed.extend(&request.nets);
                }
                References::found(pours, &ground, &routed)
            };
            plan.push((sl, rl, refs));
        }
    }
    on.limits.check(&frame, plan.len(), !request.no_images)?;
    let d = on.layers();
    let ref_nets: BTreeSet<usize> = match &request.reference_nets {
        Some(n) => n.clone(),
        None => plan
            .iter()
            .flat_map(|p| p.2.used.iter().flatten())
            .chain(ground.iter().filter(|n| {
                // The only net checked is not its own return.
                request.nets.len() > 1 || !request.nets.contains(n)
            }))
            .copied()
            .collect(),
    };
    let vias = stitches(
        board,
        &request.nets,
        &ref_nets,
        request.reference_nets.is_some(),
    );
    // A window may hide how pieces of the plane are joined, and where a gap leads.
    let whole_board = (!frame.shows(&board_bounds(board)))
        .then(|| Frame::for_board(board, &FrameSpec::default()).ok())
        .flatten();
    let board_area = (!request.no_images).then(|| board_mask_in(board, &frame));
    let mut pairs = Vec::new();
    let mut images = Vec::new();
    // The chains of each net on the signal layer at hand.
    let mut routed: Option<Routed> = None;
    for (sl, rl, refs) in plan {
        {
            if routed.as_ref().is_none_or(|r| r.layer != sl) {
                let lands = Lands::of(&d.drawing, sl, &request.nets);
                let none = Lands::default();
                let chains = request
                    .nets
                    .iter()
                    .filter_map(|&n| Some((n, tracks.get(&(sl, n))?)))
                    .map(|(n, t)| (n, chains(board, t, lands.get(&n).unwrap_or(&none))))
                    .collect();
                routed = Some(Routed {
                    layer: sl,
                    nets: chains,
                });
            }
            // Keep just this pair's plane in memory, even for a deep stack.
            let surface = |f| Surface::new(d, board, f, sl, rl, &request.nets, &refs);
            let near = surface(frame);
            let far: OnceCell<Option<Surface>> = OnceCell::new();
            let mut routes = Vec::new();
            let mut painter = board_area.as_ref().map(|area| {
                let mut c = Canvas::new(&frame, on.colors.background);
                c.mask(area, on.colors.board);
                c.mask(
                    &layer_mask_in(d, &frame, rl, None, None),
                    on.colors.other_copper,
                );
                for p in near.planes.iter().flatten() {
                    c.mask(&p.mask(&frame), on.colors.plane);
                }
                c.mask(
                    &layer_mask_in(
                        d,
                        &frame,
                        sl,
                        Some(&request.nets),
                        Some(&[ItemKind::Pad, ItemKind::Via, ItemKind::Zone]),
                    ),
                    on.colors.own_copper,
                );
                c
            });
            for (net, chains) in routed.iter().flat_map(|r| &r.nets) {
                let view = near.view(&refs, *net);
                let wide = || {
                    far.get_or_init(|| whole_board.map(surface))
                        .as_ref()
                        .map(|s| s.view(&refs, *net))
                };
                for chain in chains {
                    routes.push(measure(
                        board,
                        &view,
                        &wide,
                        *net,
                        chain,
                        search,
                        scale,
                        painter.as_mut().map(|c| (c, on.colors.uncovered)),
                    ));
                }
            }
            let image = painter.map(|mut c| {
                for r in &routes {
                    for g in &r.gaps {
                        let color = match g.kind {
                            GapKind::Split => on.colors.split,
                            GapKind::Void => on.colors.void,
                            _ => continue,
                        };
                        let gap_px = g.length_mm * frame.px_per_mm;
                        if gap_px < 16.0 {
                            let mid = [
                                f32::midpoint(g.start[0], g.end[0]),
                                f32::midpoint(g.start[1], g.end[1]),
                            ];
                            c.ring(mid, gap_px / 2.0 + 6.0, color);
                        } else {
                            c.ring(g.start, 7.0, color);
                            c.ring(g.end, 7.0, color);
                        }
                    }
                }
                for s in vias
                    .iter()
                    .filter(|s| s.layer_change && s.layers.contains(&sl))
                {
                    c.ring(s.position, 7.0, on.colors.stitch);
                    if let Some(n) = &s.nearest_return {
                        c.line(s.position, n.position, 1.5, on.colors.stitch);
                        c.ring(n.position, 4.0, on.colors.stitch);
                    }
                }
                images.push(c.finish());
                images.len() - 1
            });
            pairs.push(LayerPair {
                signal_layer: sl,
                reference_layer: rl,
                reference_nets: refs
                    .used
                    .iter()
                    .flatten()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .map(|&n| NetRef::of(board, n))
                    .collect(),
                nets: summaries(&routes),
                routes,
                image,
            });
        }
    }
    let looked = pairs
        .iter()
        .flat_map(|p: &LayerPair| &p.routes)
        .filter(|r| r.covered_mm > 0.0 || !r.gaps.is_empty())
        .map(|r| r.net.id)
        .collect();
    Ok(ReturnPathReport {
        frame,
        not_checked: not_checked(board, &request.nets, &looked),
        reference_nets: ref_nets.iter().map(|&n| NetRef::of(board, n)).collect(),
        search_mm: search,
        heat_scale_mm: scale,
        pairs,
        vias,
        images,
    }
    .in_axes_of(&frame))
}

/// The nets of the areas of copper on `layer`: zones, and filled polygons that belong to no part,
/// which is how some files hold a plane.
fn pours(board: &Board, layer: Layer) -> impl Iterator<Item = usize> {
    let zones = board.zones.iter();
    let zones = zones.filter(move |z| z.layer == layer && z.keepout.is_none());
    let areas = board.graphics.iter().filter(move |g| {
        g.layer == layer && g.filled && !g.clear && g.keepout.is_none() && g.component.is_none()
    });
    zones
        .filter_map(|z| z.net)
        .chain(areas.filter_map(|g| g.net))
}

/// The nets that make the plane of one layer pair, for each measured net.
struct References {
    /// Nets poured on the reference layer.
    pours: BTreeSet<usize>,
    /// Nets that read as ground, or the ones the caller named.
    ground: BTreeSet<usize>,
    /// How many of `pours` are ground.
    grounded: usize,
    /// The caller named the nets: a measured net may be one of them.
    given: bool,
    /// The part of `pours` and of `ground` that some measured net uses.
    used: [BTreeSet<usize>; 2],
}

impl References {
    fn given(nets: &BTreeSet<usize>) -> References {
        References {
            pours: BTreeSet::new(),
            ground: nets.clone(),
            grounded: 0,
            given: true,
            used: [BTreeSet::new(), nets.clone()],
        }
    }

    /// Ground, unless the layer is poured with something else (a power plane), which then
    /// is the return of the signals next to it. No net is its own reference.
    fn found(pours: BTreeSet<usize>, ground: &BTreeSet<usize>, measured: &[usize]) -> References {
        let mut refs = References {
            grounded: pours.intersection(ground).count(),
            pours,
            ground: ground.clone(),
            given: false,
            used: Default::default(),
        };
        let used = [0, 1].map(|k| {
            let set = if k == 0 { &refs.pours } else { &refs.ground };
            let mut users = measured.iter().filter(|&&n| refs.set_of(n) == k);
            match (users.next(), users.next()) {
                (None, _) => BTreeSet::new(),
                (Some(n), None) => set.iter().copied().filter(|m| m != n).collect(),
                _ => set.clone(),
            }
        });
        refs.used = used;
        refs
    }

    /// Which of `used` is the plane of `net`: 0 the pours, 1 ground.
    fn set_of(&self, net: usize) -> usize {
        let own = self.pours.contains(&net);
        let others = self.pours.len() - usize::from(own);
        let grounded = self.grounded - usize::from(own && self.ground.contains(&net));
        usize::from(others == 0 || grounded > 0)
    }
}

/// The copper of the reference nets on one layer, on the pixels of a frame.
struct Plane {
    /// Its pieces, net by net.
    regions: Regions,
    /// The pieces that touch, by [`Plane::join`] of all nets.
    joined: Vec<u32>,
}

impl Plane {
    fn new(
        d: &BoardDrawing,
        board: &Board,
        frame: &Frame,
        layer: Layer,
        nets: &BTreeSet<usize>,
    ) -> Plane {
        let in_nets = |n: Option<usize>| n.is_some_and(|n| nets.contains(&n));
        // The plated barrel of a reference net carries the return current too: its bore is
        // no edge or void of the plane.
        let barrel = |o: Option<Owner>| match o {
            Some(Owner::Via(i)) => board.vias.get(i).is_some_and(|v| in_nets(v.net)),
            Some(Owner::Pad(i)) => board
                .pads
                .get(i)
                .is_some_and(|p| p.has_plated_hole() && in_nets(p.net)),
            _ => false,
        };
        let map = net_map_of(
            d,
            frame,
            layer,
            None,
            |it| in_nets(it.net),
            |bore| !barrel(bore.owner),
        );
        let mut plane = Plane {
            regions: regions(&map),
            joined: Vec::new(),
        };
        plane.joined = plane.join(0);
        plane
    }

    /// For each piece (from 1) the first of the pieces it is joined to, when the pieces of
    /// map id `skip` are not there.
    fn join(&self, skip: u32) -> Vec<u32> {
        fn root(parent: &mut [u32], mut i: u32) -> u32 {
            while parent[i as usize] != i {
                parent[i as usize] = parent[parent[i as usize] as usize];
                i = parent[i as usize];
            }
            i
        }
        let mut parent: Vec<u32> = (0..=self.regions.ids.len() as u32).collect();
        let there = |r: u32| self.regions.ids[r as usize - 1] != skip;
        for &(a, b) in &self.regions.touching {
            if there(a) && there(b) {
                let (a, b) = (root(&mut parent, a), root(&mut parent, b));
                parent[a.max(b) as usize] = a.min(b);
            }
        }
        (0..parent.len() as u32)
            .map(|i| root(&mut parent, i))
            .collect()
    }

    fn mask(&self, frame: &Frame) -> Mask {
        let mut m = Mask::new(frame);
        for (b, l) in m.bits.iter_mut().zip(&self.regions.labels) {
            *b = *l != 0;
        }
        m
    }
}

/// What a layer pair is measured on: a frame, the signal nets' own lands and the planes.
struct Surface {
    frame: Frame,
    own: Mask,
    /// Of [`References::used`].
    planes: [Option<Plane>; 2],
}

impl Surface {
    fn new(
        d: &BoardDrawing,
        board: &Board,
        frame: Frame,
        signal: Layer,
        reference: Layer,
        nets: &BTreeSet<usize>,
        refs: &References,
    ) -> Surface {
        let lands = [ItemKind::Pad, ItemKind::Via];
        let plane = |nets: &BTreeSet<usize>| {
            (!nets.is_empty()).then(|| Plane::new(d, board, &frame, reference, nets))
        };
        Surface {
            own: lands_in(d, &frame, signal, Some(nets), Some(&lands)),
            planes: [plane(&refs.used[0]), plane(&refs.used[1])],
            frame,
        }
    }

    /// The surface as `net` sees it.
    fn view(&self, refs: &References, net: usize) -> View<'_> {
        let set = refs.set_of(net);
        let plane = self.planes[set].as_ref();
        // Map ids are net + 1; a net that is not on the plane needs no other joints.
        let skip = u32::try_from(net + 1)
            .ok()
            .filter(|_| !refs.given && refs.used[set].contains(&net))
            .filter(|id| plane.is_some_and(|p| p.regions.ids.contains(id)));
        View {
            frame: &self.frame,
            own: &self.own,
            skip,
            joined: match (plane, skip) {
                (Some(p), Some(id)) => Cow::Owned(p.join(id)),
                (Some(p), None) => Cow::Borrowed(&p.joined),
                (None, _) => Cow::Borrowed(&[]),
            },
            plane,
        }
    }
}

/// A [`Surface`] without the measured net's own pour in the plane.
struct View<'a> {
    frame: &'a Frame,
    own: &'a Mask,
    plane: Option<&'a Plane>,
    skip: Option<u32>,
    joined: Cow<'a, [u32]>,
}

impl View<'_> {
    /// The piece of the plane at `p`, the same for joined pieces; 0 off the plane.
    fn piece(&self, p: Pt) -> u32 {
        let (Some(plane), Some((x, y))) = (self.plane, self.frame.pixel_of(p)) else {
            return 0;
        };
        match plane.regions.labels[y as usize * self.frame.width as usize + x as usize] {
            0 => 0,
            l if self.skip == Some(plane.regions.ids[l as usize - 1]) => 0,
            l => self.joined[l as usize],
        }
    }
}

/// Track ends this close are joined, millimetres.
const JOINT_MM: f32 = 0.005;

/// A cell of the grid that joints are found on, [`JOINT_MM`] wide.
type Cell = (i64, i64);

/// The points where tracks meet, each named by the cell of the end that made it.
#[derive(Default)]
struct Joints(HashMap<Cell, Pt>);

impl Joints {
    /// The joint at `p`: that of its cell, else the nearest in a cell beside it within
    /// [`JOINT_MM`] and other than `except`, else a new one.
    fn at(&mut self, p: Pt, except: Option<Cell>) -> Cell {
        let own = (
            (p[0] / JOINT_MM).round() as i64,
            (p[1] / JOINT_MM).round() as i64,
        );
        if self.0.contains_key(&own) {
            return own;
        }
        let near = (-1..=1)
            .flat_map(|x| (-1..=1).map(move |y| (own.0.saturating_add(x), own.1.saturating_add(y))))
            .filter(|c| Some(*c) != except)
            .filter_map(|c| {
                let q = self.0.get(&c)?;
                Some(((p[0] - q[0]).hypot(p[1] - q[1]), c))
            })
            .filter(|(d, _)| *d <= JOINT_MM)
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        near.map_or_else(
            || {
                self.0.insert(own, p);
                own
            },
            |(_, c)| c,
        )
    }
}

/// The pad and via lands of one net on one layer, left to right.
#[derive(Default)]
struct Lands<'a> {
    lands: Vec<(Bounds, &'a Prim)>,
    widest: f32,
}

impl<'a> Lands<'a> {
    /// The lands of each of `nets` on `layer`.
    fn of(d: &'a Drawing, layer: Layer, nets: &BTreeSet<usize>) -> HashMap<usize, Lands<'a>> {
        let mut out: HashMap<usize, Lands<'a>> = HashMap::new();
        for it in draw_layer(d, layer).into_iter().flat_map(|l| &l.items) {
            if let Some(net) = it.net.filter(|n| nets.contains(n))
                && !it.clear
                && matches!(ItemKind::of(it), ItemKind::Pad | ItemKind::Via)
            {
                let l = out.entry(net).or_default();
                let b = it.bounds();
                l.widest = l.widest.max(b.size()[0]);
                l.lands.push((b, &it.prim));
            }
        }
        for l in out.values_mut() {
            l.lands.sort_by(|a, b| a.0.min[0].total_cmp(&b.0.min[0]));
        }
        out
    }

    /// Whether one land holds all of `points`.
    fn hold(&self, points: &[Pt]) -> bool {
        let Some(first) = points.first() else {
            return false;
        };
        let end = self.lands.partition_point(|l| l.0.min[0] <= first[0]);
        self.lands[..end]
            .iter()
            .rev()
            .take_while(|l| l.0.min[0] + self.widest >= first[0])
            .any(|(b, prim)| points.iter().all(|&p| b.contains(p) && prim_holds(prim, p)))
    }
}

/// Whether the ink of a pad or via holds `p`.
fn prim_holds(prim: &Prim, p: Pt) -> bool {
    match prim {
        Prim::Fill { rings } => rings.iter().filter(|r| point_in_ring(r, p)).count() % 2 == 1,
        Prim::Stroke {
            points,
            width,
            closed,
        } => dist_to_polyline(points, *closed, p) <= width / 2.0,
        Prim::Circle {
            center,
            radius,
            width,
        } => (p[0] - center[0]).hypot(p[1] - center[1]) <= radius + width / 2.0,
        Prim::Text { .. } | Prim::Image { .. } => false,
    }
}

/// A flattened track with the joints at its ends, and whether one land holds all of it.
struct Edge {
    piece: Piece,
    ends: [Cell; 2],
    on_land: bool,
}

/// The board's `tracks` (of one net on one layer) joined into runs between ends, branch
/// points and the `lands` of the net.
fn chains(board: &Board, tracks: &[usize], lands: &Lands<'_>) -> Vec<Chain> {
    let mut edges: Vec<Edge> = Vec::new();
    let mut joints = Joints::default();
    for &i in tracks {
        let t = &board.tracks[i];
        let flat = flatten_shape(&t.shape);
        for mut r in flat.rings {
            if flat.closed && r.first() != r.last() {
                r.push(r[0]);
            }
            let (&[first, _, ..], Some(&last)) = (&r[..], r.last()) else {
                continue;
            };
            let a = joints.at(first, None);
            // A track shorter than a joint still joins what is at its two ends.
            let b = joints.at(last, Some(a));
            edges.push(Edge {
                ends: [a, b],
                on_land: lands.hold(&r),
                piece: Piece {
                    pts: r,
                    width: len(t.width),
                    track: i,
                },
            });
        }
    }
    let mut at: HashMap<Cell, Vec<usize>> = HashMap::new();
    for (i, e) in edges.iter().enumerate() {
        let [a, b] = e.ends;
        at.entry(a).or_default().push(i);
        if b != a {
            at.entry(b).or_default().push(i);
        }
    }
    let mut used = vec![false; edges.len()];
    let mut out = Vec::new();
    // Follows the tracks from `start` along `first`, a chain up to each land on the way. A
    // piece that lies in a land goes with the chain that enters it.
    let mut follow = |start: Cell, first: usize, used: &mut Vec<bool>| {
        let (mut cur, mut e) = (start, first);
        let mut chain = Chain::new();
        let mut outside = false;
        loop {
            used[e] = true;
            let [a, b] = edges[e].ends;
            let mut p = edges[e].piece.clone();
            if a != cur {
                p.pts.reverse();
            }
            cur = if a == cur { b } else { a };
            outside |= !edges[e].on_land;
            let end = p.pts.last().copied();
            chain.push(p);
            let next = at
                .get(&cur)
                .filter(|v| v.len() == 2)
                .and_then(|v| v.iter().copied().find(|&n| !used[n]));
            let Some(n) = next else { break };
            if outside && !edges[n].on_land && end.is_some_and(|p| lands.hold(&[p])) {
                out.push(std::mem::take(&mut chain));
                outside = false;
            }
            e = n;
        }
        out.push(chain);
    };
    // Start at ends and branch points, then on the lands of loops, then whatever is left.
    let mut starts: Vec<Cell> = at
        .iter()
        .filter(|(_, v)| v.len() != 2)
        .map(|(k, _)| *k)
        .collect();
    starts.sort_unstable();
    for s in starts {
        for &e in &at[&s] {
            if !used[e] {
                follow(s, e, &mut used);
            }
        }
    }
    for lands_only in [true, false] {
        for (i, e) in edges.iter().enumerate() {
            if used[i] {
                continue;
            }
            let start = [e.piece.pts.first(), e.piece.pts.last()]
                .into_iter()
                .zip(e.ends)
                .find(|(p, _)| !e.on_land && p.is_some_and(|p| lands.hold(&[*p])))
                .map(|(_, cell)| cell);
            match start {
                Some(s) => follow(s, i, &mut used),
                None if lands_only => {}
                None => follow(e.ends[0], i, &mut used),
            }
        }
    }
    out
}

/// Clip the centreline before sampling. A small inspection window may show only
/// a few pixels of a track that extends millions of pixels off screen.
fn visible_interval(frame: &Frame, a: Pt, b: Pt) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for i in 0..2 {
        let start = f64::from(a[i]);
        let delta = f64::from(b[i]) - start;
        if delta == 0.0 {
            if a[i] < frame.min[i] || a[i] > frame.max[i] {
                return None;
            }
            continue;
        }
        let t0 = (f64::from(frame.min[i]) - start) / delta;
        let t1 = (f64::from(frame.max[i]) - start) / delta;
        lo = lo.max(t0.min(t1));
        hi = hi.min(t0.max(t1));
    }
    (hi > lo).then_some((lo, hi))
}

/// One sample along a route.
#[derive(Default)]
struct Sample {
    /// Length represented by this sample, including fractional pixels at each end.
    length: f64,
    /// On the net's own pad or via, or outside the frame: neither covered nor a gap.
    pad: bool,
    /// Outside the frame; `pad` is set too.
    outside: bool,
    p: Pt,
    normal: Pt,
    half: f32,
    covered: bool,
    label: u32,
    left: f32,
    right: f32,
    left_capped: bool,
    right_capped: bool,
}

/// Samples along `chain`, a pixel or less apart, and its length. With `search`, each covered
/// sample measures how far the plane reaches past the trace's edges.
fn sample(view: &View<'_>, chain: &[Piece], search: Option<f32>) -> (Vec<Sample>, f64) {
    let frame = view.frame;
    let step = frame.mm_per_px();
    // Distance from the centre to the first pixel without plane along `dir`, up to `max`.
    let reach = |p: Pt, dir: Pt, max: f32| -> (f32, bool) {
        // Even a diagonal must leave the frame within this many half pixels.
        for i in 0..=2 * (frame.width + frame.height + 1) {
            let s = i as f32 * step / 2.0;
            if s > max {
                break;
            }
            let q = [p[0] + dir[0] * s, p[1] + dir[1] * s];
            // The border of a window is not a plane edge: the plane reaches at least this far.
            if frame.pixel_of(q).is_none() {
                return (s, true);
            }
            if view.piece(q) == 0 {
                return (s, false);
            }
        }
        (max, true)
    };
    let mut samples: Vec<Sample> = Vec::new();
    let mut total = 0.0;
    let skip = |samples: &mut Vec<Sample>, length: f64| {
        if length > 0.0 {
            if let Some(last) = samples.last_mut().filter(|s| s.outside) {
                last.length += length;
            } else {
                samples.push(Sample {
                    pad: true,
                    outside: true,
                    length,
                    ..Sample::default()
                });
            }
        }
    };
    for piece in chain {
        let half = piece.width / 2.0;
        for &[a, b] in piece.pts.array_windows::<2>() {
            let dx = f64::from(b[0]) - f64::from(a[0]);
            let dy = f64::from(b[1]) - f64::from(a[1]);
            let l = dx.hypot(dy);
            if l <= 0.0 {
                continue;
            }
            total += l;
            let Some((lo, hi)) = visible_interval(frame, a, b) else {
                skip(&mut samples, l);
                continue;
            };
            skip(&mut samples, lo * l);
            let normal = [(-dy / l) as f32, (dx / l) as f32];
            let visible = (hi - lo) * l;
            let count = ((visible / f64::from(step)).ceil() as u32)
                .clamp(1, frame.width + frame.height + 1);
            let length = visible / f64::from(count);
            for i in 0..count {
                let t = lo + (f64::from(i) + 0.5) * (hi - lo) / f64::from(count);
                let p = [
                    dx.mul_add(t, f64::from(a[0])) as f32,
                    dy.mul_add(t, f64::from(a[1])) as f32,
                ];
                let outside = frame.pixel_of(p).is_none();
                let pad = outside || view.own.at(frame, p);
                let label = if pad { 0 } else { view.piece(p) };
                let covered = label != 0;
                let (mut left, mut right) = (0.0, 0.0);
                let (mut lc, mut rc) = (false, false);
                if let Some(search) = search.filter(|_| covered) {
                    let (r, c) = reach(p, normal, half + search);
                    left = r - half;
                    lc = c;
                    let (r, c) = reach(p, [-normal[0], -normal[1]], half + search);
                    right = r - half;
                    rc = c;
                }
                samples.push(Sample {
                    length,
                    pad,
                    outside,
                    p,
                    normal,
                    half,
                    covered,
                    label,
                    left,
                    right,
                    left_capped: lc,
                    right_capped: rc,
                });
            }
            skip(&mut samples, (1.0 - hi) * l);
        }
    }
    (samples, total)
}

/// A run of samples without plane: the first, the one after the last, and its kind.
struct Bare {
    from: usize,
    to: usize,
    kind: GapKind,
}

/// The runs of samples without plane.
fn bare_runs(samples: &[Sample]) -> Vec<Bare> {
    let gap = |s: &Sample| !s.covered && !s.pad;
    let mut out = Vec::new();
    let mut i = 0;
    while i < samples.len() {
        if !gap(&samples[i]) {
            i += 1;
            continue;
        }
        let from = i;
        while i < samples.len() && gap(&samples[i]) {
            i += 1;
        }
        // A pad next to the gap counts as off the plane.
        let label = |s: &Sample| (!s.pad).then_some(s.label);
        let before = from.checked_sub(1).and_then(|k| label(&samples[k]));
        let after = samples.get(i).and_then(label);
        let kind = match (before, after) {
            (Some(a), Some(b)) if a != b => GapKind::Split,
            (Some(_), Some(_)) => GapKind::Void,
            (None, None) => GapKind::NoPlane,
            _ => GapKind::EndsOff,
        };
        out.push(Bare { from, to: i, kind });
    }
    out
}

/// Where along the route each sample starts, and the end of the last.
fn stations(samples: &[Sample]) -> Vec<f64> {
    let mut at = vec![0.0];
    let mut sum = 0.0;
    for s in samples {
        sum += s.length;
        at.push(sum);
    }
    at
}

/// Corrects the kinds of `runs` on a frame that does not show the whole board, by the same
/// route seen on `wide`, which does.
fn see_beyond(runs: &mut [Bare], samples: &[Sample], wide: &View<'_>, chain: &[Piece]) {
    let (far, _) = sample(wide, chain, None);
    let (at, far_at) = (stations(samples), stations(&far));
    let far: Vec<(f64, f64, GapKind)> = bare_runs(&far)
        .into_iter()
        .map(|r| (far_at[r.from], far_at[r.to], r.kind))
        .collect();
    for r in runs {
        let (from, to) = (at[r.from], at[r.to]);
        let first = far.partition_point(|f| f.1 <= from);
        let overlap = |f: &(f64, f64, GapKind)| f.1.min(to) - f.0.max(from);
        let seen = far[first..]
            .iter()
            .take_while(|f| f.0 < to)
            .max_by(|a, b| overlap(a).total_cmp(&overlap(b)))
            .map(|f| f.2);
        let sides = [
            r.from.checked_sub(1).and_then(|i| samples.get(i)),
            samples.get(r.to),
        ];
        if sides.iter().flatten().any(|s| s.outside) {
            // Too narrow to see from afar: it goes on past the border like most gaps.
            let ends = sides.iter().any(|s| s.is_none_or(|s| s.pad && !s.outside));
            r.kind = seen.unwrap_or(if ends {
                GapKind::EndsOff
            } else {
                GapKind::Void
            });
        } else if r.kind == GapKind::Split
            && seen == Some(GapKind::Void)
            && to - from >= f64::from(2.0 * wide.frame.mm_per_px())
        {
            // The pieces are joined outside the window. A gap of a pixel or so there proves
            // nothing: the picture itself may close it.
            r.kind = GapKind::Void;
        }
    }
}

/// Measures one route on `view`. `wide` gives the view of the whole board when that of the
/// request shows less. `canvas` comes with the colour of uncovered trace.
#[expect(
    clippy::too_many_arguments,
    reason = "the route, its view and the limits it is held to"
)]
fn measure<'a>(
    board: &Board,
    view: &View<'_>,
    wide: &dyn Fn() -> Option<View<'a>>,
    net: usize,
    chain: &[Piece],
    search: f32,
    scale: f32,
    canvas: Option<(&mut Canvas<'_>, [u8; 3])>,
) -> Route {
    let (samples, total) = sample(view, chain, Some(search));
    // The sum of nothing is -0, which a report is not to show.
    let sum = |of: fn(&Sample) -> bool| -> f64 {
        0.0 + samples
            .iter()
            .filter(|s| of(s))
            .map(|s| s.length)
            .sum::<f64>()
    };
    let (covered, skipped) = (sum(|s| s.covered), sum(|s| s.pad));
    let side = |get: &dyn Fn(&Sample) -> (f32, bool)| -> SideStats {
        let mut st = SideStats::default();
        let mut sum = 0.0;
        // A measured edge beats a capped margin (a lower bound), whatever their sizes.
        let mut best: Option<(bool, f32)> = None;
        for s in samples.iter().filter(|s| s.covered) {
            let (m, c) = get(s);
            sum += f64::from(m) * s.length;
            if best.is_none_or(|b| (c, m) < b) {
                best = Some((c, m));
                st.at = Some(s.p);
            }
        }
        st.min_mm = best.map(|(_, m)| m);
        st.capped = best.is_some_and(|(c, _)| c);
        if covered > 0.0 {
            st.mean_mm = Some((sum / covered) as f32);
        }
        st
    };
    let left = side(&|s| (s.left, s.left_capped));
    let right = side(&|s| (s.right, s.right_capped));
    let mut runs = bare_runs(&samples);
    let outside = |i: Option<usize>| i.and_then(|i| samples.get(i)).is_some_and(|s| s.outside);
    if runs
        .iter()
        .any(|r| r.kind == GapKind::Split || outside(r.from.checked_sub(1)) || outside(Some(r.to)))
        && let Some(wide) = wide()
    {
        see_beyond(&mut runs, &samples, &wide, chain);
    }
    let gaps = runs
        .iter()
        .map(|r| {
            let run = &samples[r.from..r.to];
            Gap {
                kind: r.kind,
                start: run[0].p,
                end: run[run.len() - 1].p,
                length_mm: run.iter().map(|s| s.length).sum::<f64>() as f32,
            }
        })
        .collect();
    if let Some((c, uncovered)) = canvas {
        paint_route(c, &samples, scale, uncovered);
    }
    let mut tracks: Vec<usize> = chain.iter().map(|p| p.track).collect();
    tracks.dedup();
    let first = chain.first().map_or([0.0, 0.0], |p| p.pts[0]);
    let last = chain
        .last()
        .and_then(|p| p.pts.last().copied())
        .unwrap_or(first);
    Route {
        net: NetRef::of(board, net),
        tracks,
        start: first,
        end: last,
        length_mm: total as f32,
        covered_mm: covered as f32,
        skipped_mm: skipped as f32,
        left,
        right,
        gaps,
    }
}

/// Colours each half of the trace by the margin on its side.
fn paint_route(c: &mut Canvas<'_>, samples: &[Sample], scale: f32, uncovered: [u8; 3]) {
    let step = c.frame.mm_per_px();
    for s in samples {
        let half_step = step * 0.75;
        let along = [s.normal[1], -s.normal[0]];
        let quad = |from: f32, to: f32| -> Prim {
            let corner = |o: f32, a: f32| {
                [
                    s.p[0] + s.normal[0] * o + along[0] * a,
                    s.p[1] + s.normal[1] * o + along[1] * a,
                ]
            };
            Prim::Fill {
                rings: vec![vec![
                    corner(from, -half_step),
                    corner(to, -half_step),
                    corner(to, half_step),
                    corner(from, half_step),
                ]],
            }
        };
        // At least a pixel each side, so thin traces still show both colours.
        let h = s.half.max(step);
        if s.pad {
            continue;
        }
        if s.covered {
            c.prim(&quad(0.0, h), heat_color(s.left, scale));
            c.prim(&quad(-h, 0.0), heat_color(s.right, scale));
        } else {
            c.prim(&quad(-h, h), uncovered);
        }
    }
}

/// The totals of each net; the routes of a net are next to each other.
fn summaries(routes: &[Route]) -> Vec<NetSummary> {
    let mut out = Vec::new();
    for rs in routes.chunk_by(|a, b| a.net.id == b.net.id) {
        let length: f32 = rs.iter().map(|r| r.length_mm).sum();
        let covered: f32 = rs.iter().map(|r| r.covered_mm).sum();
        let uncovered: f32 = rs.iter().flat_map(|r| &r.gaps).map(|g| g.length_mm).sum();
        // As within a route, a measured edge beats a lower bound.
        let side = |of: fn(&Route) -> &SideStats| {
            rs.iter()
                .map(of)
                .filter_map(|s| s.min_mm.map(|m| (s.capped, m)))
                .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
        };
        let (left, right) = (side(|r| &r.left), side(|r| &r.right));
        let count = |k: &[GapKind]| {
            rs.iter()
                .flat_map(|r| &r.gaps)
                .filter(|g| k.contains(&g.kind))
                .count()
        };
        out.push(NetSummary {
            net: rs[0].net.clone(),
            length_mm: length,
            covered_pct: if covered + uncovered > 0.0 {
                (100.0 * covered / (covered + uncovered)).min(100.0)
            } else {
                0.0
            },
            min_left_mm: left.map(|s| s.1),
            left_capped: left.is_some_and(|s| s.0),
            min_right_mm: right.map(|s| s.1),
            right_capped: right.is_some_and(|s| s.0),
            splits: count(&[GapKind::Split]),
            voids: count(&[GapKind::Void]),
            off_plane: count(&[GapKind::EndsOff, GapKind::NoPlane]),
        });
    }
    out
}

/// Every via of the signal nets with the layers its tracks reach and its nearest return,
/// one of its own net only when `own_net` says so.
fn stitches(
    board: &Board,
    nets: &BTreeSet<usize>,
    refs: &BTreeSet<usize>,
    own_net: bool,
) -> Vec<Stitch> {
    let returns: Vec<(Option<usize>, Option<usize>, usize, Pt)> = board
        .vias
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            v.net
                .filter(|n| refs.contains(n))
                .map(|n| (Some(i), None, n, pt(v.position)))
        })
        .chain(board.pads.iter().enumerate().filter_map(|(i, p)| {
            p.net
                .filter(|n| refs.contains(n) && p.has_plated_hole())
                .filter(|_| p.copper.is_some_and(|s| s.from != s.to))
                .zip(p.drill)
                .map(|(n, drill)| (None, Some(i), n, pt(drill.center(p.position, p.rotation))))
        }))
        .collect();
    // Flatten each signal track once, even if many vias share its net.
    let mut tracks = HashMap::new();
    for t in &board.tracks {
        if let Some(n) = t.net.filter(|n| nets.contains(n)) {
            tracks
                .entry(n)
                .or_insert_with(Vec::new)
                .push((t, flatten_shape(&t.shape)));
        }
    }
    let mut out = Vec::new();
    for (i, v) in board.vias.iter().enumerate() {
        let Some(net) = v.net.filter(|n| nets.contains(n)) else {
            continue;
        };
        let c = pt(v.position);
        let layers: BTreeSet<_> = tracks
            .get(&net)
            .into_iter()
            .flatten()
            .filter_map(|(t, flat)| {
                let diameter = v.diameter_on(t.layer)?.max(v.drill);
                let reach = f32::midpoint(len(diameter), len(t.width)) + 0.01;
                flat.rings
                    .iter()
                    .any(|r| dist_to_polyline(r, flat.closed, c) <= reach)
                    .then_some(t.layer)
            })
            .collect();
        let nearest = returns
            .iter()
            .filter(|(via, _, n, _)| *via != Some(i) && (own_net || *n != net))
            .map(|(via, pad, n, p)| (via, pad, n, p, (p[0] - c[0]).hypot(p[1] - c[1])))
            .min_by(|a, b| a.4.total_cmp(&b.4))
            .map(|(via, pad, n, p, d)| NearestReturn {
                via: *via,
                pad: *pad,
                net: NetRef::of(board, *n),
                position: *p,
                distance_mm: d,
            });
        out.push(Stitch {
            via: i,
            net: NetRef::of(board, net),
            position: c,
            layer_change: layers.len() >= 2,
            layers: layers.into_iter().collect(),
            nearest_return: nearest,
        });
    }
    out.sort_by(|a, b| {
        b.layer_change.cmp(&a.layer_change).then_with(|| {
            let d = |s: &Stitch| {
                s.nearest_return
                    .as_ref()
                    .map_or(f32::INFINITY, |n| n.distance_mm)
            };
            d(b).total_cmp(&d(a))
        })
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::slot_board;
    use ecad_model::board::{Via, ViaProtection};
    use ecad_model::geometry::{Point, mm};
    use ecad_model::layer::LayerSpan;

    fn request() -> ReturnPathRequest {
        ReturnPathRequest {
            frame: FrameSpec {
                px_per_mm: Some(20.0),
                max_width: 2000,
                max_height: 2000,
                ..FrameSpec::default()
            },
            nets: BTreeSet::from([1]),
            ..ReturnPathRequest::default()
        }
    }

    #[test]
    fn finds_the_split_and_measures_both_sides() {
        let b = slot_board();
        let r = return_path(&b, &request()).unwrap();
        assert_eq!(r.reference_nets[0].name, "GND");
        assert_eq!(r.pairs.len(), 1);
        let p = &r.pairs[0];
        assert_eq!(
            (p.signal_layer, p.reference_layer),
            (Layer::TOP_COPPER, Layer::BOTTOM_COPPER)
        );
        assert_eq!(p.routes.len(), 1);
        let route = &p.routes[0];
        assert!((route.length_mm - 30.0).abs() < 0.01);
        // 2 mm slot under a 0.2 mm trace.
        assert_eq!(route.gaps.len(), 1, "{:?}", route.gaps);
        let g = &route.gaps[0];
        assert_eq!(g.kind, GapKind::Split);
        assert!((g.length_mm - 2.0).abs() < 0.15, "{g:?}");
        assert!((g.start[0] - 19.0).abs() < 0.1, "{g:?}");
        // The plane ends 9 mm either side of y = 10; the edge of a 0.2 mm trace is 8.9 mm
        // from it. The default search is 1 mm, so both sides are capped.
        assert!(route.left.capped && route.right.capped);
        assert_eq!(p.nets[0].splits, 1);
        assert!(p.nets[0].covered_pct > 92.0 && p.nets[0].covered_pct < 94.0);
        assert_eq!(r.images.len(), 1);
    }

    #[test]
    fn window_border_is_not_a_plane_edge() {
        let b = slot_board();
        let mut req = request();
        req.frame = FrameSpec {
            window: Some([6.0, 9.5, 10.0, 1.0]),
            px_per_mm: Some(100.0),
            max_width: 2000,
            max_height: 2000,
            ..FrameSpec::default()
        };
        let r = return_path(&b, &req).unwrap();
        let route = &r.pairs[0].routes[0];
        for side in [&route.left, &route.right] {
            // The plane runs on past the window: at least the 0.4 mm to its border.
            assert!(side.capped, "{side:?}");
            assert!(side.min_mm.is_some_and(|m| m > 0.38), "{side:?}");
        }
        // A real edge in a window is still measured: the plane ends at y = 1.
        let mut b = slot_board();
        if let ecad_model::geometry::Shape::Line { start, end } = &mut b.tracks[0].shape {
            start.y = mm(2.0);
            end.y = mm(2.0);
        }
        req.frame.window = Some([6.0, 0.5, 10.0, 2.0]);
        let r = return_path(&b, &req).unwrap();
        let route = &r.pairs[0].routes[0];
        assert!(!route.right.capped, "{:?}", route.right);
        assert!(
            (route.right.min_mm.unwrap() - 0.9).abs() < 0.02,
            "{:?}",
            route.right
        );
        assert!(route.left.capped, "{:?}", route.left);
    }

    #[test]
    fn margin_each_side() {
        let mut b = slot_board();
        // Move the trace to 1 mm above the bottom plane edge (y = 1): right margin
        // 1 - 0.1 = 0.9 mm going toward +x, left capped at 3 mm.
        if let ecad_model::geometry::Shape::Line { start, end } = &mut b.tracks[0].shape {
            start.y = mm(2.0);
            end.y = mm(2.0);
        }
        let mut req = request();
        req.search_mm = Some(3.0);
        let r = return_path(&b, &req).unwrap();
        let route = &r.pairs[0].routes[0];
        let rm = route.right.min_mm.unwrap();
        assert!((rm - 0.9).abs() < 0.06, "{rm}");
        assert!(route.left.capped, "{:?}", route.left);
        assert!((route.left.min_mm.unwrap() - 3.0).abs() < 0.06);
        // In the image, the right half is warm (small margin) and the left half blue.
        let img = &r.images[0];
        let f = r.frame;
        let (x, yl) = f.pixel_of([10.0, 2.06]).unwrap();
        let (_, yr) = f.pixel_of([10.0, 1.94]).unwrap();
        let (l, rr) = (img.pixel(x, yl), img.pixel(x, yr));
        assert!(l[2] > 200 && l[0] < 100, "left {l:?}");
        assert!(rr[0] > 150, "right {rr:?}");
    }

    #[test]
    fn stitching_distance() {
        let mut b = slot_board();
        b.copper_layer_count = 2;
        let via = |x: f64, net| Via {
            position: Point::from_mm(x, 10.0),
            diameter: mm(0.6),
            drill: mm(0.3),
            span: LayerSpan::THROUGH,
            net: Some(net),
            mask: Default::default(),
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        };
        b.vias.push(via(35.0, 1));
        b.vias.push(via(37.5, 0));
        b.tracks.push(ecad_model::board::Track {
            layer: Layer::BOTTOM_COPPER,
            width: mm(0.2),
            shape: ecad_model::geometry::Shape::Line {
                start: Point::from_mm(35.0, 10.0),
                end: Point::from_mm(38.0, 15.0),
            },
            net: Some(1),
            component: None,
            id: None,
        });
        let r = return_path(&b, &request()).unwrap();
        assert_eq!(r.vias.len(), 1);
        let s = &r.vias[0];
        assert!(s.layer_change);
        assert_eq!(s.layers, vec![Layer::TOP_COPPER, Layer::BOTTOM_COPPER]);
        let n = s.nearest_return.as_ref().unwrap();
        assert!((n.distance_mm - 2.5).abs() < 1e-3);
        assert_eq!(n.via, Some(1));
    }

    #[test]
    fn own_vias_and_the_frame_edge_are_skipped() {
        let mut b = slot_board();
        b.vias.push(Via {
            position: Point::from_mm(5.0, 10.0),
            diameter: mm(1.0),
            drill: mm(0.4),
            span: LayerSpan::THROUGH,
            net: Some(1),
            mask: Default::default(),
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
        let mut req = request();
        // The window ends at x = 30: the last 5 mm are outside.
        req.frame.window = Some([0.0, 0.0, 30.0, 20.0]);
        let r = return_path(&b, &req).unwrap();
        let route = &r.pairs[0].routes[0];
        assert!((route.skipped_mm - 5.5).abs() < 0.1, "{}", route.skipped_mm);
        // The via does not count as a stretch off the plane.
        assert!(
            route.gaps.iter().all(|g| g.kind == GapKind::Split),
            "{:?}",
            route.gaps
        );
    }

    #[test]
    fn cropped_and_subpixel_routes_conserve_length() {
        let b = slot_board();
        let f = crate::raster::tests::frame_10();
        let own = Mask::new(&f);
        let view = View {
            frame: &f,
            own: &own,
            plane: None,
            skip: None,
            joined: Cow::Borrowed(&[]),
        };
        let route = |pts| {
            let chain = [Piece {
                pts,
                width: 0.2,
                track: 0,
            }];
            measure(&b, &view, &|| None, 1, &chain, 1.0, 1.0, None)
        };
        let r = route(vec![[-2_000_000.0, 10.0], [4.0, 10.0]]);
        assert!((r.skipped_mm - 2_000_000.0).abs() < 0.1);
        assert_eq!(r.gaps.len(), 1);
        assert!((r.gaps[0].length_mm - 4.0).abs() < 1e-4);
        let r = route(vec![[5.0, 10.0], [5.03, 10.0]]);
        assert!((r.gaps[0].length_mm - 0.03).abs() < 1e-5);
        assert!((r.length_mm - r.gaps[0].length_mm).abs() < 1e-5);
    }

    #[test]
    fn blind_via_contacts_and_offset_plated_returns() {
        use ecad_model::board::{Drill, Pad, PadKind, ViaProtection};
        let mut b = slot_board();
        b.copper_layer_count = 4;
        b.vias.push(Via {
            position: Point::from_mm(15.0, 10.0),
            diameter: mm(1.4),
            drill: mm(0.3),
            span: LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::Copper(1),
            },
            net: Some(1),
            mask: Default::default(),
            layer_diameters: vec![(Layer::Copper(1), mm(0.5))],
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
        // This trace passes below the blind via. The inner one misses its reduced land.
        let mut track = b.tracks[0].clone();
        track.layer = Layer::BOTTOM_COPPER;
        b.tracks.push(track.clone());
        track.layer = Layer::Copper(1);
        track.shape = ecad_model::geometry::Shape::Line {
            start: Point::from_mm(15.5, 10.0),
            end: Point::from_mm(20.0, 10.0),
        };
        b.tracks.push(track);
        let mut pad = Pad {
            kind: PadKind::NonPlated,
            position: Point::from_mm(15.5, 10.0),
            drill: Some(Drill {
                diameter: mm(0.4),
                plated: true,
                ..Drill::default()
            }),
            net: Some(0),
            ..Pad::default()
        };
        b.pads.push(pad.clone());
        pad.kind = PadKind::ThroughHole;
        pad.position = Point::from_mm(17.0, 10.5);
        pad.rotation = 90.0;
        pad.drill.as_mut().unwrap().offset = Point::from_mm(-0.5, 0.0);
        b.pads.push(pad);
        let found = stitches(&b, &BTreeSet::from([1]), &BTreeSet::from([0]), false);
        let stitch = &found[0];
        assert_eq!(stitch.layers, vec![Layer::TOP_COPPER]);
        assert!(!stitch.layer_change);
        let ret = stitch.nearest_return.as_ref().unwrap();
        assert_eq!(ret.pad, Some(1));
        assert!((ret.distance_mm - 2.0).abs() < 1e-5);
    }

    #[test]
    fn needs_nets() {
        let b = slot_board();
        let mut req = request();
        req.nets.clear();
        assert_eq!(return_path(&b, &req).unwrap_err().code, "no_nets");
    }
}
