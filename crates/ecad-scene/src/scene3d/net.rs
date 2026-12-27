//! Highlighted nets' copper drawn over the board: built in steps between frames and cached
//! per net.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_model::Board;
use ecad_model::board::NetId;
use pcb_scene3d::{NetFilter, SceneOptions, build_net_overlay};

use super::{Scene3dData, grow, next_generation};

/// Nets whose copper stays built after they stop being highlighted.
const CACHED: usize = 8;

/// Triangles one [`NetHighlighter::update`] call builds before it returns to the frame. A
/// signal net is done in one call; a ground pour takes one layer per call.
const TRIANGLES_PER_CALL: usize = 20_000;

/// What [`NetHighlighter::update`] has for the nets asked for.
#[derive(Debug, Clone)]
pub enum NetOverlay {
    /// No net is highlighted.
    None,
    /// Still building: `done` of `total` nets are ready. Keep showing the previous overlay
    /// and call again next frame.
    Building {
        /// Nets ready.
        done: usize,
        /// Nets asked for.
        total: usize,
    },
    /// The nets' copper, ready for `Scene3dView::set_net_overlay`. The same set of
    /// nets gives the same `Arc` again, so the view uploads nothing new.
    Ready(Arc<Scene3dData>),
}

struct Job {
    net: NetId,
    steps: Vec<NetFilter>,
    next: usize,
    data: Scene3dData,
}

/// Builds and caches the copper of highlighted nets for a `Scene3dView`.
///
/// Any number of nets can be highlighted together; each net is built and cached on its own,
/// so adding a net to the set builds only that net. Each net is built from the board one copper layer at a time (then its plated holes), as
/// many steps per call as stay under a small amount of geometry, so a large pour never
/// holds a frame for the whole board. No thread or timer is used, so it runs the same on
/// the web. Make a new one (or call [`Self::clear`]) when the board or options change.
pub struct NetHighlighter {
    options: SceneOptions,
    cache: Vec<(NetId, Arc<Scene3dData>)>,
    job: Option<Job>,
    /// The last set handed out, and its combined overlay.
    shown: Option<(BTreeSet<NetId>, Arc<Scene3dData>)>,
}

impl std::fmt::Debug for NetHighlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetHighlighter")
            .field(
                "cached",
                &self.cache.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            )
            .field("building", &self.job.as_ref().map(|j| j.net))
            .finish_non_exhaustive()
    }
}

impl NetHighlighter {
    /// A highlighter for scenes built with `options` (the same as the board's scene).
    pub fn new(options: SceneOptions) -> Self {
        Self {
            options,
            cache: Vec::new(),
            job: None,
            shown: None,
        }
    }

    /// Forgets every overlay, for a changed board.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.job = None;
        self.shown = None;
    }

    /// Advances toward the overlay of `nets` on `board` and reports it. Call it every frame
    /// while the result is [`NetOverlay::Building`].
    pub fn update(&mut self, board: &Board, nets: &BTreeSet<NetId>) -> NetOverlay {
        if nets.is_empty() {
            self.job = None;
            return NetOverlay::None;
        }
        if let Some((set, data)) = &self.shown
            && set == nets
        {
            return NetOverlay::Ready(Arc::clone(data));
        }
        let mut budget = TRIANGLES_PER_CALL;
        let mut parts = Vec::with_capacity(nets.len());
        for &net in nets {
            match self.net(board, net, &mut budget) {
                Some(data) => parts.push(data),
                None => {
                    return NetOverlay::Building {
                        done: parts.len(),
                        total: nets.len(),
                    };
                }
            }
        }
        // Keep the nets shown now, and as many of the others as fit.
        while self.cache.len() > CACHED.max(nets.len()) {
            let Some(i) = self.cache.iter().position(|(n, _)| !nets.contains(n)) else {
                break;
            };
            self.cache.remove(i);
        }
        let data = Arc::new(if let [one] = parts.as_slice() {
            Scene3dData::clone(one)
        } else {
            combine(&parts)
        });
        self.shown = Some((nets.clone(), Arc::clone(&data)));
        NetOverlay::Ready(data)
    }

    /// One net's copper, when built; otherwise builds more of it within `budget` triangles.
    fn net(&mut self, board: &Board, net: NetId, budget: &mut usize) -> Option<Arc<Scene3dData>> {
        if let Some(i) = self.cache.iter().position(|(n, _)| *n == net) {
            let hit = self.cache.remove(i);
            let data = Arc::clone(&hit.1);
            self.cache.push(hit);
            return Some(data);
        }
        if *budget == 0 {
            return None;
        }
        let started = self.job.take().filter(|job| job.net == net);
        let mut job = started.unwrap_or_else(|| Job {
            net,
            steps: steps(board, net),
            next: 0,
            data: Scene3dData::default(),
        });
        while job.next < job.steps.len() && *budget > 0 {
            let scene = build_net_overlay(board, &self.options, &job.steps[job.next]);
            let part = Scene3dData::board_only(&scene);
            *budget = budget.saturating_sub(part.triangle_count().max(1));
            append(&mut job.data, part);
            job.next += 1;
        }
        if job.next < job.steps.len() {
            self.job = Some(job);
            return None;
        }
        job.data.generation = next_generation();
        let data = Arc::new(job.data);
        self.cache.push((net, Arc::clone(&data)));
        Some(data)
    }
}

/// Adds `part`'s meshes to `data`, which takes its frame from its first part.
fn append(data: &mut Scene3dData, part: Scene3dData) {
    if data.meshes.is_empty() {
        data.origin = part.origin;
        data.thickness = part.thickness;
        data.bounds = super::EMPTY_BOX;
    }
    if !part.meshes.is_empty() {
        grow(&mut data.bounds, part.bounds.0);
        grow(&mut data.bounds, part.bounds.1);
    }
    // Each part counts its meshes from 0, and is all copper of the board. Here each needs a name of
    // its own.
    let start = data.meshes.len() as u32;
    data.meshes.extend(part.meshes.into_iter().map(|mut mesh| {
        mesh.id.index += start;
        mesh
    }));
}

/// Several nets' overlays as one. The meshes share their buffers with the per-net
/// overlays, so a net already on the GPU is not uploaded again.
fn combine(parts: &[Arc<Scene3dData>]) -> Scene3dData {
    let mut data = Scene3dData::default();
    for part in parts {
        append(&mut data, Scene3dData::clone(part));
    }
    data.generation = next_generation();
    data
}

/// One step per copper layer the net has anything on, then one for its plated holes.
fn steps(board: &Board, net: NetId) -> Vec<NetFilter> {
    let on = Some(net);
    let mut steps: Vec<NetFilter> = board
        .copper_layers()
        .into_iter()
        .filter(|&layer| {
            board.tracks.iter().any(|t| t.net == on && t.layer == layer)
                || board.zones.iter().any(|z| z.net == on && z.layer == layer)
                || board
                    .graphics
                    .iter()
                    .any(|g| g.net == on && g.layer == layer)
                || board
                    .pads
                    .iter()
                    .any(|p| p.net == on && p.copper_on(layer).is_some())
                || board
                    .vias
                    .iter()
                    .any(|v| v.net == on && v.span.contains(layer))
                || ecad_draw::board::is_negative_plane(board, layer)
        })
        .map(|layer| NetFilter {
            net,
            layers: Some(vec![layer]),
            barrels: false,
        })
        .collect();
    steps.push(NetFilter {
        net,
        layers: Some(Vec::new()),
        barrels: true,
    });
    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::board::{Track, Via, ViaMask, ViaProtection};
    use ecad_model::geometry::{Contour, Point, Shape, mm};
    use ecad_model::layer::{Layer, LayerSpan};

    fn set(nets: &[NetId]) -> BTreeSet<NetId> {
        nets.iter().copied().collect()
    }

    fn board(tracks: usize) -> Board {
        let track = |i: usize| Track {
            layer: Layer::TOP_COPPER,
            width: mm(0.2),
            // Separate short tracks on a grid, so their copper does not merge.
            shape: Shape::Line {
                start: Point::from_mm(-9.0 + (i % 40) as f64 * 0.45, -4.5 + (i / 40) as f64 * 0.4),
                end: Point::from_mm(-8.8 + (i % 40) as f64 * 0.45, -4.5 + (i / 40) as f64 * 0.4),
            },
            net: Some(0),
            component: None,
            id: None,
        };
        Board {
            thickness: mm(1.6),
            copper_layer_count: 2,
            outlines: vec![Contour::rect(
                Point::from_mm(-10.0, -5.0),
                Point::from_mm(10.0, 5.0),
            )],
            tracks: (0..tracks).map(track).collect(),
            vias: vec![Via {
                position: Point::from_mm(0.0, 4.0),
                diameter: mm(0.8),
                drill: mm(0.4),
                span: LayerSpan::THROUGH,
                net: Some(1),
                mask: [ViaMask::Covered; 2],
                layer_diameters: Vec::new(),
                protection: ViaProtection::default(),
                component: None,
                id: None,
            }],
            ..Board::default()
        }
    }

    #[test]
    fn a_small_net_is_ready_at_once_and_then_cached() {
        let b = board(3);
        let mut h = NetHighlighter::new(SceneOptions::default());
        let NetOverlay::Ready(first) = h.update(&b, &set(&[0])) else {
            panic!("{h:?}");
        };
        assert!(!first.meshes.is_empty());
        assert!(first.meshes.iter().all(|m| m.component.is_none()));
        let NetOverlay::Ready(again) = h.update(&b, &set(&[0])) else {
            panic!("{h:?}");
        };
        assert!(Arc::ptr_eq(&first, &again));
        assert!(matches!(h.update(&b, &set(&[])), NetOverlay::None));
        // The via's net: both lands, then its barrel.
        let NetOverlay::Ready(via) = h.update(&b, &set(&[1])) else {
            panic!("{h:?}");
        };
        assert!(
            via.meshes
                .iter()
                .any(|m| m.surface == super::super::Surface::Copper)
        );
        assert_ne!(via.generation, first.generation);
    }

    #[test]
    fn a_large_net_is_built_over_several_calls() {
        // Enough copper on one layer to pass the per-call budget.
        let b = board(800);
        let mut both = b.clone();
        both.tracks.extend(b.tracks.iter().map(|t| Track {
            layer: Layer::BOTTOM_COPPER,
            ..t.clone()
        }));
        let mut h = NetHighlighter::new(SceneOptions::default());
        let mut calls = 0;
        let data = loop {
            calls += 1;
            match h.update(&both, &set(&[0])) {
                NetOverlay::Ready(d) => break d,
                NetOverlay::Building { done, total } => assert!(done < total),
                NetOverlay::None => panic!(),
            }
            assert!(calls < 10);
        };
        assert!(calls > 1, "{calls}");
        assert!(
            data.meshes
                .iter()
                .any(|m| m.surface == super::super::Surface::CoveredCopper)
        );
    }

    #[test]
    fn several_nets_share_each_nets_cached_copper() {
        let b = board(3);
        let mut h = NetHighlighter::new(SceneOptions::default());
        let NetOverlay::Ready(zero) = h.update(&b, &set(&[0])) else {
            panic!("{h:?}");
        };
        let NetOverlay::Ready(both) = h.update(&b, &set(&[0, 1])) else {
            panic!("{h:?}");
        };
        let NetOverlay::Ready(one) = h.update(&b, &set(&[1])) else {
            panic!("{h:?}");
        };
        assert_eq!(both.meshes.len(), zero.meshes.len() + one.meshes.len());
        // Net 0's meshes in the pair are the very buffers built for it alone.
        for (a, b) in zero.meshes.iter().zip(&both.meshes) {
            assert!(Arc::ptr_eq(&a.vertices, &b.vertices));
        }
        let NetOverlay::Ready(again) = h.update(&b, &set(&[0, 1])) else {
            panic!("{h:?}");
        };
        let names: BTreeSet<_> = both.meshes.iter().map(|m| m.id).collect();
        assert_eq!(names.len(), both.meshes.len(), "each mesh has its own name");
        assert_ne!(again.generation, zero.generation);
        assert_eq!(again.meshes.len(), both.meshes.len());
    }
}
