//! Markers for the host's setup, separate from measured values and from board review.

use std::sync::Arc;

use ecad_field::V3;
use ecad_scene::internal::own_region;
use egui::{Align2, Color32, Pos2, Stroke, vec2};

use super::fields::NEAR;
use super::view::Pass;
use super::{
    FeatureFilter, Filter, HighlightedMesh, HighlightedSurface, MeshHighlight, Scene3dEvents,
    Scene3dView, marks,
};
use crate::assembly::{FeatureId, FeatureKind};
use crate::material::RegionId;
use crate::plate::Plate;

/// What a geometry click in [`Scene3dView::placement`] may propose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// A point on the picked body, in the frame of its instance.
    Point,
    /// A physical face. A temporary cut has no such face.
    Surface,
    /// The solid or board layer that owns the mesh.
    Solid,
    /// The component that owns the mesh, all of its bodies. The anchor is that of [`Self::Solid`], whose
    /// region names the component. A body that is of none is picked alone.
    Component,
    /// The instance, whose number and frame the anchor of [`Self::Point`] has.
    Instance,
}

/// A location in millimetres. Save the revision of the geometry with it, and the version
/// of [`Features`](crate::assembly::Features) for a face discovered from triangles.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SetupAnchor {
    /// A free point in scene coordinates, supplied by the host.
    World(V3),
    /// A point that follows an instance.
    Local {
        /// The instance of this point.
        instance: u32,
        /// The instance revision at placement.
        revision: u64,
        /// Coordinates in the instance.
        point: V3,
    },
    /// A face and where it was picked.
    Surface {
        /// The name of the physical feature, including its instance and revision.
        face: FeatureId,
        /// Coordinates in the instance.
        point: V3,
    },
    /// A region from [`Scene3dData::regions`](super::Scene3dData::regions).
    Solid {
        /// The name of the region.
        region: RegionId,
        /// The instance revision at placement.
        revision: u64,
        /// Coordinates in the instance.
        point: V3,
    },
}

/// What the host gives for one marker in [`Scene3dView::setup`]: a dot for a point on a surface or in space.
/// For a solid, a layer or a face show [`Scene3dView::setup_highlight`] and keep its marker disabled.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupMarker {
    /// An opaque ID, unique among this view's markers.
    pub id: String,
    /// Short name. It need not be unique.
    pub label: String,
    /// The position and its reference.
    pub anchor: SetupAnchor,
    /// Fill and selection colour.
    pub color: Color32,
    /// Disabled markers are checked but neither painted nor picked.
    pub enabled: bool,
    /// Draw the ring and the label even when the pointer is away.
    pub selected: bool,
}

impl SetupAnchor {
    /// Where the marker belongs, independent of the camera. Missing, changed or invalid
    /// references have no place, even if another body covers the same point.
    pub fn resolve(self, view: &mut Scene3dView) -> Option<V3> {
        let local = |instance, revision, p| {
            (view.data.instance_revision(instance) == Some(revision))
                .then(|| view.data.instance_transform(instance).point(p))
        };
        let world = match self {
            Self::World(point) => point,
            Self::Local {
                instance,
                revision,
                point,
            } => local(instance, revision, point)?,
            Self::Surface { face, point } => {
                if view.feature(face).ok()?.kind != FeatureKind::Face {
                    return None;
                }
                view.data
                    .instance_transform(face.mesh.instance)
                    .point(point)
            }
            Self::Solid {
                region,
                revision,
                point,
            } => {
                let world = local(region.instance, revision, point)?;
                view.data
                    .meshes
                    .iter()
                    .any(|m| m.has_pixels() && own_region(m) == region)
                    .then_some(world)?
            }
        };
        world
            .iter()
            .all(|&v| (v as f32).is_finite())
            .then_some(world)
    }

    fn shown(self, view: &Scene3dView, filter: &Filter, at: V3) -> bool {
        let clip = view.clip.as_ref().filter(|c| c.removes(at));
        let kept = |mesh| clip.is_none_or(|c| !c.cuts(mesh));
        match self {
            Self::World(_) => clip.is_none_or(|c| !c.cuts_everything()),
            Self::Local { instance, .. } => view
                .data
                .meshes
                .iter()
                .any(|m| m.id.instance == instance && filter.has(m) && kept(m.id)),
            Self::Surface { face, .. } => view.is_shown(face, filter) && kept(face.mesh),
            Self::Solid { region, .. } => view
                .data
                .meshes
                .iter()
                .any(|m| own_region(m) == region && filter.has(m) && kept(m.id)),
        }
    }
}

/// Places in the current frame, in paint order.
#[derive(Default)]
pub(super) struct Markers {
    places: Vec<(usize, Pos2)>,
    hovered: Option<usize>,
    /// Where a click would put a point.
    preview: Option<Pos2>,
}

/// The radius of the dot of a point.
const DOT: f32 = 5.0;

impl Scene3dView {
    /// Centres on a marker, including one behind a body. Keeps the angle and the zoom.
    /// Returns false and leaves the camera alone for a missing or stale marker.
    pub fn focus_setup(&mut self, id: &str) -> bool {
        let marker = self.setup.iter().find(|m| m.id == id && m.enabled);
        let Some(point) = marker.map(|m| m.anchor).and_then(|a| a.resolve(self)) else {
            return false;
        };
        self.picture.fitted = true;
        self.camera.target = point.map(|v| v as f32);
        true
    }

    /// A highlight of what a marker is on: the solid or layer of [`SetupAnchor::Solid`] and the face
    /// of [`SetupAnchor::Surface`], with the coats of a board that lie on it. A point gives none, and
    /// neither does a stale reference. Pass it to [`Self::set_highlight`], those of several markers
    /// joined with [`MeshHighlight::join`].
    ///
    /// With a `strength` of 1 it is all in `color`, as for what is selected. Below 1 the colour is a tint
    /// that leaves the look of the part to be seen, as for what is only set.
    pub fn setup_highlight(
        &mut self,
        anchor: SetupAnchor,
        color: Color32,
        strength: f32,
    ) -> Option<MeshHighlight> {
        let look = HighlightedMesh {
            color,
            presence: strength,
        };
        if let SetupAnchor::Surface { face, .. } = anchor {
            anchor.resolve(self)?;
            let surfaces = self.face_triangles(face).iter();
            let surfaces = surfaces.map(|(mesh, triangles)| HighlightedSurface {
                mesh: *mesh,
                triangles: Some(Arc::clone(triangles)),
                look,
            });
            return Some(MeshHighlight {
                surfaces: surfaces.collect(),
                ..MeshHighlight::default()
            });
        }
        let SetupAnchor::Solid {
            region, revision, ..
        } = anchor
        else {
            return None;
        };
        if self.data.instance_revision(region.instance) != Some(revision) {
            return None;
        }
        let mut highlight = MeshHighlight::default();
        for m in self
            .data
            .meshes
            .iter()
            .filter(|m| m.has_pixels() && own_region(m) == region)
        {
            if strength < 1.0 {
                highlight.surfaces.push(HighlightedSurface {
                    mesh: m.id,
                    triangles: None,
                    look,
                });
            } else {
                highlight.meshes.insert(m.id, look);
            }
        }
        let is_empty = highlight.meshes.is_empty() && highlight.surfaces.is_empty();
        (!is_empty).then_some(highlight)
    }

    fn propose(&mut self, pass: &Pass<'_>, at: Pos2, placement: Placement) -> Option<SetupAnchor> {
        let hit = self.solid(pass.rect, &pass.filter, at)?;
        let mesh = hit.mesh?;
        if hit.cut_face {
            return None;
        }
        let instance = mesh.instance;
        let revision = self.data.instance_revision(instance)?;
        let point = self
            .data
            .instance_transform(instance)
            .inverse()
            .point(hit.world);
        Some(match placement {
            Placement::Point | Placement::Instance => SetupAnchor::Local {
                instance,
                revision,
                point,
            },
            Placement::Solid | Placement::Component => SetupAnchor::Solid {
                region: own_region(self.data.mesh(mesh)?),
                revision,
                point,
            },
            Placement::Surface => {
                // The assembly finder schedules work for large meshes and rejects temporary cut faces.
                let feature = self
                    .feature_under(pass.rect, &pass.filter, at, FeatureFilter::Faces)
                    .ok()??;
                SetupAnchor::Surface {
                    face: feature.id,
                    point,
                }
            }
        })
    }

    /// A marker takes only its own click. Placement takes all geometry clicks, including misses.
    pub(super) fn setup_pointer(
        &mut self,
        pass: &Pass<'_>,
        markers: &mut Markers,
        ev: &mut Scene3dEvents,
    ) -> bool {
        // Those in the picture, and for each its place unless it is drawn through what hides it.
        let (mut found, mut places) = (Vec::new(), Vec::new());
        for i in 0..self.setup.len() {
            let anchor = self.setup[i].anchor;
            let Some(p) = anchor.resolve(self) else {
                ev.unresolved.push(self.setup[i].id.clone());
                continue;
            };
            let through_parts = self.show_selected_setup_through_parts && self.setup[i].selected;
            if self.setup[i].enabled
                && anchor.shown(self, &pass.filter, p)
                && let Some(at) = self.position_drawn(p)
            {
                found.push((i, at));
                places.push((!through_parts).then_some(p));
            }
        }
        let seen = self.places_seen(&pass.filter, places.clone(), NEAR, |f| &mut f.markers);
        let asked = found.into_iter().zip(places.iter().zip(seen));
        let shown = asked.filter(|(_, (place, seen))| place.is_none() || *seen);
        markers.places = shown.map(|(found, _)| found).collect();
        if pass.is_captured || self.is_choosing() {
            return false;
        }
        if ev.cancelled {
            return true;
        }
        let clicked = pass.clicked_at();
        let at = clicked.or_else(|| pass.resting_at());
        if let Some(placement) = self.placement {
            if let Some(at) = at
                && let Some(anchor) = self.propose(pass, at, placement)
            {
                markers.preview = (placement == Placement::Point).then_some(at);
                self.picture.pointed = self.pointed_by(placement, anchor).map(Arc::new);
                ev.preview = Some(anchor);
                ev.candidate = clicked.map(|_| anchor);
            }
            return true;
        }
        markers.hovered = at.and_then(|p| {
            markers
                .places
                .iter()
                .rev()
                .find(|(_, center)| center.distance(p) <= 8.0)
                .map(|(i, _)| *i)
        });
        if let Some(i) = markers.hovered
            && clicked.is_some()
        {
            ev.setup_clicked = Some(self.setup[i].id.clone());
            return true;
        }
        false
    }

    pub(super) fn paint_setup(&self, pass: &Pass<'_>, markers: &Markers) {
        let painter = pass.ui.painter_at(pass.rect);
        let mut taken = Vec::new();
        for &(i, center) in &markers.places {
            let marker = &self.setup[i];
            let color = marker.color;
            painter.circle(center, DOT, color, Stroke::new(1.5, marks::read_on(color)));
            if marker.selected || markers.hovered == Some(i) {
                painter.circle_stroke(center, 9.0, Stroke::new(2.0, color));
                if !marker.label.is_empty() {
                    Plate::new(
                        &painter,
                        (marker.label.clone(), self.look.text_size),
                        self.look.plate(),
                        Align2::LEFT_CENTER,
                        center + vec2(13.0, 0.0),
                    )
                    .clear_of(&mut taken, pass.rect)
                    .edged(color)
                    .paint(&painter);
                }
            }
        }
        if let Some(at) = markers.preview {
            let color = self.look.hovered;
            painter.circle(at, DOT, color, Stroke::new(1.5, marks::read_on(color)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ecad_field::{Plane, Transform};
    use egui::{Event, Key, Modifiers, pos2};
    use pcb_scene3d::{Material, mesh::Mesh};

    use super::*;
    use crate::assembly::Pose;
    use crate::canvas::fixture::Harness;
    use crate::scene3d::fixture::frame;
    use crate::scene3d::{Clip, Scene3dData, Scene3dLook, ViewPreset};

    fn block(revision: u64) -> Arc<Scene3dData> {
        let body = Mesh::block("case", [-3.0; 3], [3.0; 3]);
        let paint = Material::from_srgb_f32("ink", [0.8; 4], 0.4, 0.2);
        let data = Scene3dData::from_meshes([(body, paint)]).with_revision(revision);
        Arc::new(Scene3dData::assembled([(7, &data, Transform::IDENTITY)]).unwrap())
    }

    fn marker(id: &str, anchor: SetupAnchor) -> SetupMarker {
        SetupMarker {
            id: id.to_owned(),
            label: "A".to_owned(),
            color: Color32::RED,
            anchor,
            enabled: true,
            selected: false,
        }
    }

    fn top(h: &mut Harness) -> (Scene3dView, Pos2) {
        let mut view = Scene3dView::new(block(12));
        view.camera.preset(ViewPreset::Top);
        view.set_assembly_editing(true);
        frame(h, &mut view);
        let p = view.project([0.5, 1.0, 3.0]).unwrap();
        (view, p)
    }

    /// PV-V3D-10.1
    #[test]
    fn all_picks_follow_the_instance_until_its_geometry_changes() {
        let mut h = Harness::new();
        let (mut view, p) = top(&mut h);
        for placement in [Placement::Point, Placement::Solid, Placement::Surface] {
            view.placement = Some(placement);
            h.hover(p.x, p.y);
            let preview = frame(&mut h, &mut view).preview.unwrap();
            h.click(p.x, p.y);
            let ev = frame(&mut h, &mut view);
            assert_eq!(ev.candidate, Some(preview));
            assert!(ev.assembly.is_empty() && ev.clicked.is_none() && ev.probe_clicked.is_none());
            assert!(view.setup.iter().all(|m| m.anchor != preview));
            let valid = match preview {
                SetupAnchor::Local {
                    instance: 7,
                    revision: 12,
                    ..
                } => Placement::Point,
                SetupAnchor::Solid {
                    region,
                    revision: 12,
                    ..
                } => {
                    assert_eq!(region, view.data.regions()[0].id);
                    assert_eq!(
                        view.setup_highlight(preview, Color32::GOLD, 1.0)
                            .unwrap()
                            .meshes
                            .len(),
                        1
                    );
                    Placement::Solid
                }
                SetupAnchor::Surface { face, .. } => {
                    assert_eq!(face.revision, 12);
                    assert_eq!(view.feature(face).unwrap().kind, FeatureKind::Face);
                    Placement::Surface
                }
                _ => panic!("unexpected {preview:?}"),
            };
            assert_eq!(valid, placement);
            view.setup.push(marker(&format!("{placement:?}"), preview));
        }
        view.placement = None;
        view.set_instance_pose(7, Pose::at([5.0, 6.0, 7.0]))
            .unwrap();
        for i in 0..view.setup.len() {
            let [x, y, z] = view.setup[i].anchor.resolve(&mut view).unwrap();
            assert!((x - 5.5).abs() + (y - 7.0).abs() + (z - 10.0).abs() < 1e-4);
        }
        assert!(view.focus_setup("Surface"));
        let previous = view.camera;
        view.set_data(block(13));
        assert_eq!(
            frame(&mut h, &mut view).unresolved,
            ["Point", "Solid", "Surface"]
        );
        assert!(!view.focus_setup("Surface"));
        assert_eq!(view.camera, previous);
        view.set_data(Arc::default());
        assert_eq!(frame(&mut h, &mut view).unresolved.len(), 3);
    }

    /// What is highlighted of the scene: whole meshes, and triangles of a mesh.
    fn lit(of: &MeshHighlight) -> (usize, Vec<usize>) {
        let faces = of
            .surfaces
            .iter()
            .map(|s| s.triangles.as_ref().map_or(0, |t| t.len() / 3));
        (of.meshes.len(), faces.collect())
    }

    /// PV-V3D-10.2
    #[test]
    fn a_solid_lights_up_whole_and_a_surface_only_its_face() {
        let mut h = Harness::new();
        let (mut view, p) = top(&mut h);
        h.hover(p.x, p.y);
        let mut picked = |view: &mut Scene3dView, placement| {
            view.placement = Some(placement);
            frame(&mut h, view).preview.unwrap()
        };
        let solid = picked(&mut view, Placement::Solid);
        let surface = picked(&mut view, Placement::Surface);
        let point = picked(&mut view, Placement::Point);
        let mut all = view.setup_highlight(solid, Color32::RED, 1.0).unwrap();
        assert_eq!(lit(&all), (1, vec![]));
        let face = view.setup_highlight(surface, Color32::BLUE, 1.0).unwrap();
        // The two triangles of the top of a block, all at its height.
        assert_eq!(lit(&face), (0, vec![2]));
        let shown = &face.surfaces[0];
        let triangles = shown.triangles.as_ref().unwrap();
        assert_eq!(shown.look.color, Color32::BLUE);
        let mesh = view.data.mesh(shown.mesh).unwrap();
        let heights = (triangles.iter()).map(|i| mesh.vertices[*i as usize * 6 + 2]);
        assert!(heights.clone().all(|z| (z - 3.0).abs() < 1e-6));
        // The same list again, so that a frame uploads nothing.
        let again = view.setup_highlight(surface, Color32::BLUE, 1.0).unwrap();
        assert!(Arc::ptr_eq(
            again.surfaces[0].triangles.as_ref().unwrap(),
            triangles
        ));
        assert_eq!(view.setup_highlight(point, Color32::RED, 1.0), None);
        all.join(face);
        assert_eq!(lit(&all), (1, vec![2]));
        // A tint lies on all of the solid, which keeps its look.
        let tint = view.setup_highlight(solid, Color32::RED, 0.5).unwrap();
        assert!(tint.meshes.is_empty());
        assert!(tint.surfaces[0].triangles.is_none());
        assert_eq!(tint.surfaces[0].look.presence.to_bits(), 0.5_f32.to_bits());
        // A changed part has no such face any more.
        view.set_data(block(13));
        for stale in [solid, surface] {
            assert_eq!(view.setup_highlight(stale, Color32::RED, 1.0), None);
        }
    }

    /// PV-V3D-10.3
    #[test]
    fn what_a_click_would_pick_lights_up_under_the_pointer() {
        let mut h = Harness::new();
        let (mut view, p) = top(&mut h);
        view.set_assembly_editing(false);
        let mut lit = |view: &mut Scene3dView, placement, at: Pos2| {
            view.placement = placement;
            h.hover(at.x, at.y);
            frame(&mut h, view);
            let lit = view.picture.pointed.as_ref()?;
            let faces = lit.surfaces.iter().map(|s| s.1.len() / 3);
            Some((lit.meshes.len(), faces.sum::<usize>()))
        };
        assert_eq!(lit(&mut view, None, p), None);
        assert_eq!(lit(&mut view, Some(Placement::Solid), p), Some((1, 0)));
        assert_eq!(lit(&mut view, Some(Placement::Surface), p), Some((0, 2)));
        assert_eq!(lit(&mut view, Some(Placement::Point), p), None);
        assert_eq!(lit(&mut view, Some(Placement::Instance), p), Some((1, 0)));
        assert_eq!(lit(&mut view, Some(Placement::Component), p), Some((1, 0)));
        let beside = pos2(2.0, 2.0);
        assert_eq!(lit(&mut view, Some(Placement::Solid), beside), None);
        assert_eq!(view.highlight(), None, "the host's own stays as it is");
    }

    /// PV-V3D-10.3
    #[test]
    fn only_a_point_has_a_dot_under_the_pointer() {
        let mut h = Harness::new();
        let (mut view, p) = top(&mut h);
        view.set_assembly_editing(false);
        h.hover(p.x, p.y);
        let mut dots = |placement| {
            view.placement = Some(placement);
            let shapes = h.shapes(|ui| {
                view.show(ui, &std::collections::BTreeSet::new());
            });
            let at = shapes.iter().filter(|s| match &s.shape {
                egui::Shape::Circle(c) => c.center.distance(p) < 1.0,
                _ => false,
            });
            at.count()
        };
        assert_eq!(dots(Placement::Point), 1);
        for element in [
            Placement::Solid,
            Placement::Surface,
            Placement::Component,
            Placement::Instance,
        ] {
            assert_eq!(dots(element), 0, "{element:?}");
        }
    }

    /// PV-V3D-10.2
    #[test]
    fn the_ground_of_a_label_is_as_see_through_as_that_of_others() {
        for look in [Scene3dLook::default(), Scene3dLook::light()] {
            let mut h = Harness::new();
            let (mut view, _) = top(&mut h);
            view.look = look;
            view.setup.push(SetupMarker {
                selected: true,
                ..marker("a", SetupAnchor::World([0.5, 1.0, 3.0]))
            });
            let grounds = |shapes: Vec<egui::epaint::ClippedShape>| -> Vec<Color32> {
                let rects = shapes.iter().filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.stroke.color == Color32::RED => Some(r.fill),
                    _ => None,
                });
                rects.collect()
            };
            let shapes = h.shapes(|ui| {
                view.show(ui, &std::collections::BTreeSet::new());
            });
            assert_eq!(grounds(shapes), [view.look.plate()[1]]);
            assert!(!view.look.plate()[1].is_opaque());
        }
    }

    /// PV-V3D-10.2
    #[test]
    fn occlusion_clip_visibility_and_disabled_state_apply_to_clicks() {
        let mut h = Harness::new();
        let (mut view, p) = top(&mut h);
        let anchor = SetupAnchor::Local {
            instance: 7,
            revision: 12,
            point: [0.5, 1.0, 3.0],
        };
        view.setup = vec![
            marker("a", anchor),
            marker("b", anchor),
            marker("bad", SetupAnchor::World([f64::NAN; 3])),
            marker("under", SetupAnchor::World([0.5, 1.0, -3.0])),
        ];
        h.click(p.x, p.y);
        let ev = frame(&mut h, &mut view);
        assert_eq!(ev.setup_clicked.as_deref(), Some("b"));
        assert_eq!(ev.unresolved, ["bad"]);
        assert!(ev.assembly.is_empty() && ev.clicked.is_none());
        view.setup[1].enabled = false;
        h.click(p.x, p.y);
        assert_eq!(frame(&mut h, &mut view).setup_clicked.as_deref(), Some("a"));
        view.clip = Some(Clip::new(Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap()));
        h.click(p.x, p.y);
        assert!(frame(&mut h, &mut view).setup_clicked.is_none());
        view.placement = Some(Placement::Surface);
        h.click(p.x, p.y);
        let ev = frame(&mut h, &mut view);
        assert!(ev.candidate.is_none() && ev.clicked.is_none());
        view.clip = None;
        view.placement = None;
        view.setup.pop();
        view.set_instance_visible(7, false);
        h.click(p.x, p.y);
        let ev = frame(&mut h, &mut view);
        assert!(ev.setup_clicked.is_none());
        assert_eq!(ev.unresolved, ["bad"]);
    }

    /// PV-V3D-10.2
    #[test]
    fn internal_markers_require_selection_and_opt_in_and_obey_target_visibility() {
        let mut h = Harness::new();
        let (mut view, _) = top(&mut h);
        // Result inspection has no assembly gizmo. A click on the enclosing block
        // in edit mode would select it and put a drag handle over the next click.
        view.set_assembly_editing(false);
        let point = [0.5, 1.0, 1.0];
        let anchor = SetupAnchor::Local {
            instance: 7,
            revision: 12,
            point,
        };
        view.setup = vec![marker("inner", anchor), marker("other", anchor)];
        let click = |h: &mut Harness, view: &mut Scene3dView| {
            let at = view.seen(point).unwrap();
            h.click(at.x, at.y);
            frame(h, view)
        };
        view.setup[0].selected = true;
        assert!(!view.is_visible(point));
        assert!(!view.show_selected_setup_through_parts);
        view.show_selected_setup_through_parts = true;
        assert_eq!(
            click(&mut h, &mut view).setup_clicked.as_deref(),
            Some("inner")
        );
        assert!(!view.is_visible(point));
        view.show_selected_setup_through_parts = false;
        assert!(click(&mut h, &mut view).setup_clicked.is_none());
        view.show_selected_setup_through_parts = true;
        view.setup[0].selected = false;
        assert!(click(&mut h, &mut view).setup_clicked.is_none());
        view.setup[0].selected = true;
        view.setup[0].enabled = false;
        assert!(click(&mut h, &mut view).setup_clicked.is_none());
        view.setup[0].enabled = true;
        view.clip = Some(Clip::new(Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap()));
        assert!(click(&mut h, &mut view).setup_clicked.is_none());
        view.clip = None;
        view.set_instance_visible(7, false);
        assert!(click(&mut h, &mut view).setup_clicked.is_none());
        view.set_instance_visible(7, true);
        view.set_data(block(13));
        let events = click(&mut h, &mut view);
        assert!(events.setup_clicked.is_none());
        assert_eq!(events.unresolved, ["inner", "other"]);
    }

    /// PV-V3D-10.3
    #[test]
    fn escape_ends_placement_and_returns_clicks_to_the_host() {
        let mut h = Harness::new();
        let (mut view, p) = top(&mut h);
        view.placement = Some(Placement::Point);
        h.click(1.0, 1.0);
        let ev = frame(&mut h, &mut view);
        assert!(ev.candidate.is_none() && ev.clicked.is_none());
        h.event(Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let ev = frame(&mut h, &mut view);
        assert!(ev.cancelled && ev.candidate.is_none() && view.placement.is_none());
        h.click(p.x, p.y);
        let ev = frame(&mut h, &mut view);
        assert!(!ev.cancelled && ev.clicked.flatten().is_some());
        assert_eq!(view.selected_instance(), Some(7));
    }
}
