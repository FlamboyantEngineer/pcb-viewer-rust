//! Values along a line, and their plot.

use std::sync::Arc;

use ecad_field::geometry::{add, scaled, unit};
use ecad_field::profile::profile_with;
use ecad_field::{
    ColorScale, FieldError, FieldInfo, Mapping, Position, ProfilePoint, Reading, Spacing, Stats,
    V3, Volume, VolumeHit, number, profile,
};
use egui::{
    Align2, Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2,
};

use super::pick::{Bound, Candidate, Picker, Spot, bind, bind_planes, probe, read};
use super::pins::reason;
use super::places::is_same_surface;
use super::{FieldLayer, FieldPlane, Probe, SampleId};
use crate::scene3d::{Clip, CpuMesh, MeshId, Scene3dData};

/// The values of one field along a line, as plain data.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// The field with its unit and its frame.
    pub info: FieldInfo,
    /// The places in order, with the distance along the line, the value or why there is none, and
    /// the sample.
    pub points: Vec<ProfilePoint>,
    /// The mesh that each place reads. `None` where there is none, on a plane and in a volume.
    pub on: Vec<Option<MeshId>>,
}

/// A [`Profile`] shown in a 3D view.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileMark {
    /// The values. The line is solid where it has some and dotted where it has none.
    pub profile: Arc<Profile>,
    /// The index of the place that gets a marker, such as [`ProfilePlotEvents::hovered`]. It is empty
    /// where something hides the place.
    pub at: Option<usize>,
}

/// How far beside a surface a line on it is looked for, so that rounding does not lose it.
const BESIDE: f64 = 1e-3;

fn hit(probe: &Probe) -> VolumeHit {
    VolumeHit {
        reading: probe.reading,
        sample: probe.sample.map(|s| match s {
            SampleId::Vertex(i) | SampleId::Triangle(i) | SampleId::Cell(i) => i as usize,
            SampleId::Grid(i) | SampleId::Volume(i) => i,
        }),
        interpolated: probe.interpolated,
    }
}

impl Profile {
    /// The values of a volume along `path`, as [`profile()`] gives them.
    ///
    /// # Errors
    /// As [`profile()`].
    pub fn of_volume(
        info: FieldInfo,
        volume: &dyn Volume<f32>,
        path: &[V3],
        spacing: Spacing,
    ) -> Result<Self, FieldError> {
        let points = profile(volume, path, spacing)?;
        let on = vec![None; points.len()];
        Ok(Self { info, points, on })
    }

    fn read(
        info: &FieldInfo,
        path: &[V3],
        spacing: Spacing,
        mut read: impl FnMut(V3) -> Option<Probe>,
    ) -> Result<Self, FieldError> {
        let mut on = Vec::new();
        let points = profile_with(path, spacing, |p| {
            let probe = read(p);
            on.push(probe.as_ref().and_then(|p| p.mesh));
            probe.as_ref().map_or(VolumeHit::OUTSIDE, hit)
        })?;
        Ok(Self {
            info: info.clone(),
            points,
            on,
        })
    }

    /// Counts and bounds of the values.
    pub fn stats(&self) -> Stats {
        Stats::of(self.points.iter().map(ProfilePoint::reading))
    }

    /// The length of the line in millimetres.
    pub fn length(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.distance)
    }

    /// The index of the place nearest to a distance along the line.
    pub fn nearest(&self, distance: f64) -> Option<usize> {
        let after = self.points.partition_point(|p| p.distance < distance);
        let near = [after.checked_sub(1), Some(after)].into_iter().flatten();
        let away = |i: &usize| Some((self.points.get(*i)?.distance - distance).abs());
        near.filter_map(|i| Some((away(&i)?, i)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i)| i)
    }
}

impl FieldLayer {
    /// The values on the surfaces along `path`, a line between two points clicked for instance. At
    /// each place the nearest surface of the layer that lies within `reach` millimetres up or down
    /// `across` is read, by the rules of the probes. Where there is none the profile has a gap, and
    /// so it has where the surface has no value. A gap narrower than the spacing can fall between
    /// two places.
    ///
    /// Meshes that `scene` does not have are not read: give the scene shown. Neither is what `clip`
    /// takes away. It needs no view and can be done on another thread.
    ///
    /// # Errors
    /// As [`profile()`], and [`FieldError::Range`] when `across` has no direction or `reach` is not a
    /// number of at least 0.
    pub fn profile(
        &self,
        scene: &Scene3dData,
        clip: Option<&Clip>,
        path: &[V3],
        spacing: Spacing,
        across: V3,
        reach: f64,
    ) -> Result<Profile, FieldError> {
        let places = self.profile_places(scene, clip, path, spacing, across, reach)?;
        places.read(scene, self)
    }

    /// The places of [`Self::profile`] on the surfaces, to read them in frame after frame of a field.
    ///
    /// # Errors
    /// As [`Self::profile`].
    pub fn profile_places(
        &self,
        scene: &Scene3dData,
        clip: Option<&Clip>,
        path: &[V3],
        spacing: Spacing,
        across: V3,
        reach: f64,
    ) -> Result<ProfilePlaces, FieldError> {
        let up = unit(across).ok_or(FieldError::Range)?;
        if !(reach.is_finite() && reach >= 0.0) {
            return Err(FieldError::Range);
        }
        let bound = bind(scene, &[self.switched_on()]);
        let surfaces: Vec<_> = candidates(scene, clip, &bound).collect();
        let mut picker = Picker::default();
        let mut on = Vec::new();
        profile_with(path, spacing, |p| {
            let mut nearest: Option<(f64, Spot)> = None;
            for way in [scaled(up, -1.0), up] {
                let start = add(p, scaled(way, -BESIDE));
                let found = picker.place(&surfaces, start, way);
                let found = found.filter(|(far, _, _)| *far <= reach + 2.0 * BESIDE);
                if let Some((far, spot, _)) = found
                    && nearest.is_none_or(|(near, _)| far < near)
                {
                    nearest = Some((far, spot));
                }
            }
            on.push(nearest.map(|(_, spot)| spot));
            VolumeHit::<f32>::OUTSIDE
        })?;
        Ok(ProfilePlaces {
            path: path.to_vec(),
            spacing,
            surfaces: surfaces.iter().map(|c| c.mesh.clone()).collect(),
            on,
        })
    }
}

/// The places of a line on the surfaces of a layer. Finding them takes most of the time of
/// [`FieldLayer::profile`], and they hold for each frame on the same surfaces.
#[derive(Debug, Clone)]
pub struct ProfilePlaces {
    path: Vec<V3>,
    spacing: Spacing,
    surfaces: Vec<CpuMesh>,
    /// For each place of the profile where it is on them.
    on: Vec<Option<Spot>>,
}

impl ProfilePlaces {
    /// The values of `layer` at these places.
    ///
    /// # Errors
    /// [`FieldError::Revision`] when the layer is on other surfaces or they were moved.
    pub fn read(&self, scene: &Scene3dData, layer: &FieldLayer) -> Result<Profile, FieldError> {
        let bound = bind(scene, &[layer.switched_on()]);
        let parts: Vec<(&CpuMesh, &Bound)> = (bound.iter())
            .filter_map(|b| Some((b.surface(scene)?, b)))
            .collect();
        let mut pairs = parts.iter().zip(&self.surfaces);
        let same = pairs.all(|((now, _), then)| now.id == then.id && is_same_surface(now, then));
        if parts.len() != self.surfaces.len() || !same {
            return Err(FieldError::Revision);
        }
        let mut on = self.on.iter();
        Profile::read(layer.info(), &self.path, self.spacing, |_| {
            let spot = on.next().copied().flatten()?;
            let (mesh, bound) = parts.get(spot.surface)?;
            read(mesh, &[bound], spot.triangle, spot.weights)
        })
    }
}

/// The surfaces that carry the layer.
fn candidates<'a>(
    scene: &'a Scene3dData,
    clip: Option<&'a Clip>,
    bound: &'a [Bound],
) -> impl Iterator<Item = Candidate<'a>> {
    bound.iter().filter_map(move |b| {
        Some(Candidate {
            mesh: b.surface(scene)?,
            clip: b.clip(scene, clip),
            cut_face: false,
            parts: vec![b],
        })
    })
}

impl FieldPlane {
    /// The values along `path`, whose points are moved into the plane. A slice asks its volume, so
    /// the values do not depend on how finely it is drawn.
    ///
    /// # Errors
    /// As [`profile()`].
    pub fn profile(
        self: &Arc<Self>,
        scene: &Scene3dData,
        path: &[V3],
        spacing: Spacing,
    ) -> Result<Profile, FieldError> {
        let plane = *self.plane();
        let path: Vec<V3> = path
            .iter()
            .map(|p| plane.point(plane.project(*p)))
            .collect();
        let bound = bind_planes(scene, std::slice::from_ref(self));
        let mut picker = Picker::default();
        let down = scaled(plane.normal(), -1.0);
        Profile::read(self.info(), &path, spacing, |p| {
            let start = add(p, scaled(down, -1.0));
            let (_, probe) = probe(&mut picker, candidates(scene, None, &bound), start, down)?;
            Some(probe)
        })
    }
}

/// What happened in a [`profile_plot`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ProfilePlotEvents {
    /// The place under the pointer, by its index in [`Profile::points`]. Give it to
    /// [`ProfileMark::at`] to see where it is.
    pub hovered: Option<usize>,
    /// The widget.
    pub response: Response,
}

/// Space beside the plot for its texts.
const LEFT: f32 = 52.0;
const TOP: f32 = 20.0;
const BOTTOM: f32 = 30.0;
const RIGHT: f32 = 12.0;

/// The scale of the values: the mapping of `like` over the bounds of the profile.
fn vertical(profile: &Profile, like: Option<&ColorScale>) -> Option<ColorScale> {
    let stats = profile.stats();
    let mapping = like.map_or(Mapping::Linear, ColorScale::mapping);
    if let (Mapping::Cyclic { .. }, Some(like)) = (mapping, like) {
        // A phase keeps the start of its turn.
        return stats.bounds.map(|_| like.clone());
    }
    let whole = ColorScale::automatic(mapping, &stats).ok().flatten();
    whole.or_else(|| {
        ColorScale::automatic(Mapping::Linear, &stats)
            .ok()
            .flatten()
    })
}

/// Pieces of the curve and, for each gap, where it starts and ends in points and why it is one.
#[derive(Debug, Default, PartialEq)]
struct Curve {
    pieces: Vec<Vec<Pos2>>,
    gaps: Vec<(f32, f32, String)>,
}

fn curve(profile: &Profile, scale: &ColorScale, plot: Rect) -> Curve {
    let long = profile.length().max(f64::MIN_POSITIVE);
    let x = |d: f64| plot.left() + (d / long) as f32 * plot.width();
    let turns = matches!(scale.mapping(), Mapping::Cyclic { .. });
    let mut out = Curve::default();
    // How high the place before was drawn, unless it was a gap.
    let mut before: Option<f32> = None;
    let points = &profile.points;
    for (i, p) in points.iter().enumerate() {
        let (reading, at) = (p.reading(), x(p.distance));
        let placed = reading.value().and_then(|v| match scale.position(v) {
            Position::At(t) => Some((t, pos2(at, plot.bottom() - t * plot.height()))),
            _ => None,
        });
        let Some((t, place)) = placed else {
            let why = match reading {
                // Not positive on a logarithmic scale.
                Reading::Value(_) => "zero or less",
                Reading::None(why) => reason(why),
            };
            // Half the way to its neighbours: what lies between is not known.
            let half = |j: Option<usize>| {
                let other = j.and_then(|j| points.get(j)).map_or(at, |q| x(q.distance));
                f32::midpoint(at, other)
            };
            let (from, to) = (half(i.checked_sub(1)), half(Some(i + 1)));
            match out.gaps.last_mut() {
                Some((_, end, w)) if w == why && before.is_none() => *end = to,
                _ => out.gaps.push((from, to, why.to_owned())),
            }
            before = None;
            continue;
        };
        // The end of a turn lies next to its start.
        let joined = before.is_some_and(|b| !turns || (t - b).abs() <= 0.5);
        match out.pieces.last_mut() {
            Some(piece) if joined => piece.push(place),
            _ => out.pieces.push(vec![place]),
        }
        before = Some(t);
    }
    for piece in &mut out.pieces {
        thin(piece);
    }
    out
}

/// Leaves the lowest and the highest of the points in each column of the screen, in their order.
fn thin(piece: &mut Vec<Pos2>) {
    let column = |p: &Pos2| (p.x * 2.0).floor() as i32;
    if piece.len() < 4 {
        return;
    }
    let mut out = Vec::new();
    for same in piece.chunk_by(|a, b| column(a) == column(b)) {
        let by_height = |a: &(usize, &Pos2), b: &(usize, &Pos2)| a.1.y.total_cmp(&b.1.y);
        let all = || same.iter().enumerate();
        let ends = [all().min_by(by_height), all().max_by(by_height)];
        let mut keep: Vec<usize> = ends.into_iter().flatten().map(|(i, _)| i).collect();
        keep.extend([0, same.len() - 1]);
        keep.sort_unstable();
        keep.dedup();
        out.extend(keep.into_iter().map(|i| same[i]));
    }
    *piece = out;
}

/// Plots the values over the distance along the line. Where there is no value the curve is broken
/// and the background says so. `like` gives the kind of scale, such as logarithmic, and is best the
/// one of the layer; the bounds are those of the profile. Takes `size` points.
pub fn profile_plot(
    ui: &mut Ui,
    profile: &Profile,
    like: Option<&ColorScale>,
    size: Vec2,
) -> ProfilePlotEvents {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    let (ink, weak) = (visuals.text_color(), visuals.weak_text_color());
    let faint = Stroke::new(1.0, weak.gamma_multiply(0.35));
    let font = FontId::proportional(11.0);
    let info = &profile.info;
    let unit = if info.unit.is_empty() {
        String::new()
    } else {
        format!(" [{}]", info.unit)
    };
    let title = format!("{}{unit}, frame {}", info.name, info.frame.label());
    painter.text(
        rect.left_top() + vec2(4.0, 2.0),
        Align2::LEFT_TOP,
        title,
        font.clone(),
        ink,
    );
    let plot = Rect::from_min_max(rect.min + vec2(LEFT, TOP), rect.max - vec2(RIGHT, BOTTOM));
    let mut events = ProfilePlotEvents {
        hovered: None,
        response,
    };
    if !plot.is_positive() {
        return events;
    }
    let middle = |text: &str| {
        painter.text(
            plot.center(),
            Align2::CENTER_CENTER,
            text,
            font.clone(),
            ink,
        );
    };
    let along = ColorScale::linear(0.0, profile.length() as f32).ok();
    for tick in along
        .iter()
        .flat_map(|s| s.ticks((plot.width() / 60.0) as usize))
    {
        let x = plot.left() + tick.position * plot.width();
        painter.line_segment(
            [pos2(x, plot.bottom()), pos2(x, plot.bottom() + 3.0)],
            faint,
        );
        let at = pos2(x, plot.bottom() + 4.0);
        painter.text(at, Align2::CENTER_TOP, tick.label, font.clone(), weak);
    }
    let below = pos2(plot.center().x, rect.bottom() - 1.0);
    painter.text(
        below,
        Align2::CENTER_BOTTOM,
        "mm along the line",
        font.clone(),
        weak,
    );
    let Some(scale) = vertical(profile, like) else {
        painter.rect_filled(plot, 0.0, weak.gamma_multiply(0.15));
        middle("No value along this line");
        return events;
    };
    let curve = curve(profile, &scale, plot);
    for (from, to, why) in &curve.gaps {
        // A narrow gap has to be seen too.
        let wide = (to - from).max(1.5);
        let band = Rect::from_min_size(pos2(*from, plot.top()), vec2(wide, plot.height()));
        let band = band.intersect(plot);
        painter.rect_filled(band, 0.0, weak.gamma_multiply(0.22));
        let text = painter.layout_no_wrap(why.clone(), font.clone(), weak);
        if text.size().x + 6.0 < band.width() {
            painter.galley(band.center() - text.size() / 2.0, text, weak);
        }
    }
    for tick in scale.ticks((plot.height() / 24.0) as usize) {
        let y = plot.bottom() - tick.position * plot.height();
        painter.line_segment([pos2(plot.left(), y), pos2(plot.right(), y)], faint);
        let at = pos2(plot.left() - 4.0, y);
        painter.text(at, Align2::RIGHT_CENTER, tick.label, font.clone(), weak);
    }
    let line = Stroke::new(2.0, visuals.hyperlink_color);
    for piece in curve.pieces {
        match piece.as_slice() {
            [alone] => {
                painter.circle_filled(*alone, 2.0, line.color);
            }
            _ => {
                painter.add(Shape::line(piece, line));
            }
        }
    }
    let pointer = events
        .response
        .hover_pos()
        .filter(|p| plot.expand2(vec2(RIGHT, TOP)).contains(*p));
    if let Some(pointer) = pointer {
        let part = ((pointer.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        events.hovered = profile.nearest(f64::from(part) * profile.length());
    }
    if let Some(p) = events.hovered.and_then(|i| profile.points.get(i)) {
        let part = p.distance / profile.length().max(f64::MIN_POSITIVE);
        let x = plot.left() + part as f32 * plot.width();
        painter.line_segment(
            [pos2(x, plot.top()), pos2(x, plot.bottom())],
            Stroke::new(1.0, ink),
        );
        let value = match p.reading() {
            Reading::Value(v) => {
                if let Position::At(t) = scale.position(v) {
                    let at = pos2(x, plot.bottom() - t * plot.height());
                    painter.circle(
                        at,
                        4.0,
                        line.color,
                        Stroke::new(2.0, visuals.extreme_bg_color),
                    );
                }
                format!("{} {}", number(v), info.unit)
            }
            Reading::None(why) => reason(why).to_owned(),
        };
        let text = format!("{} at {:.3} mm", value.trim_end(), p.distance);
        let text = painter.layout_no_wrap(text, font, Color32::WHITE);
        let place = if x + text.size().x + 14.0 > plot.right() {
            Align2::RIGHT_TOP.anchor_size(
                pos2(x - 6.0, plot.top() + 2.0),
                text.size() + vec2(8.0, 4.0),
            )
        } else {
            Align2::LEFT_TOP.anchor_size(
                pos2(x + 6.0, plot.top() + 2.0),
                text.size() + vec2(8.0, 4.0),
            )
        };
        painter.rect_filled(place, 3.0, Color32::from_black_alpha(210));
        painter.galley(place.min + vec2(4.0, 2.0), text, Color32::WHITE);
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_field::Validity;

    fn made(readings: &[Reading]) -> Profile {
        let mut i = 0;
        let path = [[0.0; 3], [(readings.len() - 1) as f64, 0.0, 0.0]];
        let points = profile_with(&path, Spacing::Step(1.0), |_| {
            i += 1;
            VolumeHit {
                reading: readings[i - 1],
                ..VolumeHit::OUTSIDE
            }
        });
        Profile {
            info: FieldInfo::default(),
            on: vec![None; readings.len()],
            points: points.unwrap(),
        }
    }

    const PLOT: Rect = Rect {
        min: Pos2::ZERO,
        max: pos2(100.0, 100.0),
    };

    #[test]
    fn a_gap_breaks_the_curve_and_is_named_by_its_reason() {
        let v = Reading::Value;
        let (masked, missing) = (Validity::Masked, Validity::Missing);
        let none = Reading::None;
        let p = made(&[
            v(0.0),
            v(1.0),
            none(masked),
            none(masked),
            none(missing),
            v(2.0),
        ]);
        let scale = vertical(&p, None).unwrap();
        assert_eq!(scale.range(), (0.0, 2.0));
        let curve = curve(&p, &scale, PLOT);
        assert_eq!(
            curve.pieces,
            [
                vec![pos2(0.0, 100.0), pos2(20.0, 50.0)],
                vec![pos2(100.0, 0.0)]
            ]
        );
        assert_eq!(
            curve.gaps,
            [
                (30.0, 70.0, "masked".to_owned()),
                (70.0, 90.0, "no data".to_owned())
            ]
        );
    }

    #[test]
    fn a_phase_is_not_joined_across_the_end_of_its_turn() {
        let p = made(&[150.0, 179.0, -170.0, -120.0].map(Reading::Value));
        let phase = ColorScale::cyclic(-180.0, 360.0).unwrap();
        let scale = vertical(&p, Some(&phase)).unwrap();
        let pieces = curve(&p, &scale, PLOT).pieces;
        assert_eq!(pieces.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2]);
    }

    /// A value and the scale can start their turn at different places.
    #[test]
    fn a_phase_is_joined_by_where_it_is_drawn() {
        let phase = ColorScale::cyclic(-180.0, 360.0).unwrap();
        let pieces = |values: &[f32]| {
            let p = made(
                &values
                    .iter()
                    .copied()
                    .map(Reading::Value)
                    .collect::<Vec<_>>(),
            );
            let pieces = curve(&p, &phase, PLOT).pieces;
            pieces.iter().map(Vec::len).collect::<Vec<_>>()
        };
        assert_eq!(pieces(&[170.0, 190.0]), [1, 1]);
        assert_eq!(pieces(&[350.0, 359.0, 1.0, 10.0]), [4]);
    }

    #[test]
    fn a_peak_of_one_place_among_many_is_still_drawn() {
        let mut values = vec![Reading::Value(0.0); 10_001];
        values[5003] = Reading::Value(7.0);
        let p = made(&values);
        let curve = curve(&p, &vertical(&p, None).unwrap(), PLOT);
        assert!(curve.pieces[0].len() < 1000);
        assert!(curve.pieces[0].iter().any(|p| p.y == 0.0));
        assert_eq!(p.nearest(5003.4), Some(5003));
        assert_eq!(p.nearest(1e9), Some(10_000));
    }
}
