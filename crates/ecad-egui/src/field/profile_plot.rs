//! The plot of the values along a line.

use std::sync::Arc;

use ecad_field::{ColorScale, Mapping, Position, Reading, number};
use egui::{
    Align2, Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2,
};

use super::Profile;
use crate::assembly::LengthUnit;
use crate::scene3d::SceneWord;
use crate::words::{FieldWord, ViewWord, decimals, say};

/// A [`Profile`] shown in a 3D view.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileMark {
    /// The values. The line is solid where it has some and dotted where it has none.
    pub profile: Arc<Profile>,
    /// The index of the place that gets a marker, such as [`ProfilePlotEvents::hovered`]. It is empty
    /// where something hides the place.
    pub at: Option<usize>,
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
    gaps: Vec<(f32, f32, ViewWord<'static>)>,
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
            let why: ViewWord<'static> = match reading {
                // Not positive on a logarithmic scale.
                Reading::Value(_) => FieldWord::NotPositive.into(),
                Reading::None(why) => SceneWord::NoValue(why).into(),
            };
            // Half the way to its neighbours: what lies between is not known.
            let half = |j: Option<usize>| {
                let other = j.and_then(|j| points.get(j)).map_or(at, |q| x(q.distance));
                f32::midpoint(at, other)
            };
            let (from, to) = (half(i.checked_sub(1)), half(Some(i + 1)));
            match out.gaps.last_mut() {
                Some((_, end, w)) if *w == why && before.is_none() => *end = to,
                _ => out.gaps.push((from, to, why)),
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
/// one of the layer; the bounds are those of the profile. Distances are written in `unit`. Takes `size` points.
pub fn profile_plot(
    ui: &mut Ui,
    profile: &Profile,
    like: Option<&ColorScale>,
    unit: LengthUnit,
    size: Vec2,
) -> ProfilePlotEvents {
    let ctx = ui.ctx().clone();
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    let (ink, weak) = (visuals.text_color(), visuals.weak_text_color());
    let faint = Stroke::new(1.0, weak.gamma_multiply(0.35));
    let font = FontId::proportional(11.0);
    let info = &profile.info;
    let of = if info.unit.is_empty() {
        String::new()
    } else {
        format!(" [{}]", info.unit)
    };
    let frame = info.frame.label();
    let frame = say(&ctx, FieldWord::Frame(&frame));
    let title = format!("{}{of}, {frame}", info.name);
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
    let middle = |text: String| {
        painter.text(
            plot.center(),
            Align2::CENTER_CENTER,
            text,
            font.clone(),
            ink,
        );
    };
    let along = ColorScale::linear(0.0, unit.from_mm(profile.length()) as f32).ok();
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
        say(&ctx, FieldWord::AlongLine(unit)),
        font.clone(),
        weak,
    );
    let Some(scale) = vertical(profile, like) else {
        painter.rect_filled(plot, 0.0, weak.gamma_multiply(0.15));
        middle(say(&ctx, FieldWord::NothingAlongLine).into_owned());
        return events;
    };
    let curve = curve(profile, &scale, plot);
    for (from, to, why) in &curve.gaps {
        // A narrow gap has to be seen too.
        let wide = (to - from).max(1.5);
        let band = Rect::from_min_size(pos2(*from, plot.top()), vec2(wide, plot.height()));
        let band = band.intersect(plot);
        painter.rect_filled(band, 0.0, weak.gamma_multiply(0.22));
        let text = painter.layout_no_wrap(say(&ctx, *why).into_owned(), font.clone(), weak);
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
            Reading::None(why) => say(&ctx, SceneWord::NoValue(why)).into_owned(),
        };
        let digits = decimals(unit, 3);
        let distance = unit.from_mm(p.distance);
        let text = FieldWord::At {
            value: value.trim_end(),
            distance: &format!("{distance:.digits$} {}", unit.symbol()),
        };
        let text = say(&ctx, text).into_owned();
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
    use ecad_field::profile::profile_with;
    use ecad_field::{FieldInfo, Spacing, Validity, VolumeHit};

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
                (30.0, 70.0, SceneWord::NoValue(masked).into()),
                (70.0, 90.0, SceneWord::NoValue(missing).into())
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
