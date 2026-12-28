//! The colour bar.

use ecad_field::{ColorScale, Mapping, Position, Stats, Validity};
#[cfg(feature = "legend")]
use rusty_components::theme::Weight;

#[cfg(not(feature = "legend"))]
use egui::{Align2, FontId, Mesh, Sense, Shape, StrokeKind, vec2};
use egui::{Color32, Pos2, Rect, Response, Stroke, Ui, pos2};

use crate::scene3d::SceneWord;
use crate::words::{FieldWord as Word, ViewWord, say};

/// How wide the bar with its texts is at least.
#[cfg(feature = "legend")]
const LEAST_WIDTH: f32 = 112.0;
#[cfg(not(feature = "legend"))]
const BAR: f32 = 16.0;
#[cfg(not(feature = "legend"))]
const LINE: f32 = 16.0;

/// Shows the colours of a scale with its marks, unit and lines of equal value, and below it the
/// signs for what `stats` counts beside values in range. It takes `height` points, or more where its
/// signs would have no place, and as much width as its texts need.
pub fn color_legend(
    ui: &mut Ui,
    title: &str,
    scale: &ColorScale,
    stats: Option<&Stats>,
    height: f32,
) -> Response {
    let notes = stats.map_or_else(Vec::new, |s| notes(scale, s));
    bar(ui, title, scale, notes, height)
}

/// The same key as [`color_legend`] lying down, `width` points wide and only as high as its lines of
/// text need. It is for a view with little room beside the geometry.
#[cfg(feature = "legend")]
pub fn color_strip(
    ui: &mut Ui,
    title: &str,
    scale: &ColorScale,
    stats: Option<&Stats>,
    width: f32,
) -> Response {
    let notes = stats.map_or_else(Vec::new, |s| notes(scale, s));
    let legend = key(title, scale, (width / 45.0) as usize).horizontal();
    // The widget makes itself high enough for its title, ramp and signs.
    ui.add(signs(ui.ctx(), legend, notes).size(width, 1.0))
}

/// The same for what is drawn also where it has no data.
pub(crate) fn full_legend(
    ui: &mut Ui,
    title: &str,
    scale: &ColorScale,
    stats: &Stats,
    height: f32,
) -> Response {
    bar(ui, title, scale, full_notes(scale, stats), height)
}

#[cfg(feature = "legend")]
pub(super) fn key(title: &str, scale: &ColorScale, count: usize) -> rusty_components::ColorLegend {
    let stops = (0..=255_u8).map(|i| {
        let t = f32::from(i) / 255.0;
        let [r, g, b] = scale.palette().color(t);
        (t, Color32::from_rgb(r, g, b))
    });
    rusty_components::ColorLegend::new(title, stops)
        .unit(scale.unit())
        .ticks(
            scale
                .ticks(count)
                .into_iter()
                .map(|t| (t.position, t.label)),
        )
        .lines(levels(scale))
}

#[cfg(feature = "legend")]
fn bar(
    ui: &mut Ui,
    title: &str,
    scale: &ColorScale,
    notes: Vec<(Sign, ViewWord<'static>)>,
    height: f32,
) -> Response {
    let count = (height / 28.0) as usize;
    let theme = rusty_components::Theme::of(ui);
    let font = theme.control_font(rusty_components::Size::Sm, Weight::Regular);
    let wide = |text: String| {
        let ink = Color32::PLACEHOLDER;
        ui.painter()
            .layout_no_wrap(text, font.clone(), ink)
            .size()
            .x
    };
    // Beside its marks and signs the widget has its ramp and up to two gaps.
    let beside = rusty_components::Size::Sm.icon_size(theme.tokens) + ui.spacing().item_spacing.x;
    let heading = match scale.unit() {
        "" => title.to_owned(),
        unit => format!("{title} [{unit}]"),
    };
    let marks = scale.ticks(count).into_iter().map(|t| t.label);
    let names = notes
        .iter()
        .map(|(_, word)| say(ui.ctx(), *word).into_owned());
    let width = (marks.chain(names)).map(|text| wide(text) + beside);
    let width = width.fold(wide(heading).max(LEAST_WIDTH), f32::max);
    let legend = key(title, scale, count);
    ui.add(signs(ui.ctx(), legend, notes).size(width.ceil(), height))
}

#[cfg(feature = "legend")]
fn signs(
    ctx: &egui::Context,
    legend: rusty_components::ColorLegend,
    notes: Vec<(Sign, ViewWord<'static>)>,
) -> rusty_components::ColorLegend {
    notes.into_iter().fold(legend, |legend, (sign, word)| {
        legend.paint_swatch(say(ctx, word), move |painter, rect| {
            sign.paint(painter, rect);
        })
    })
}

// Keep color_legend available to hosts that build without the widget library.
#[cfg(not(feature = "legend"))]
fn bar(
    ui: &mut Ui,
    title: &str,
    scale: &ColorScale,
    notes: Vec<(Sign, ViewWord<'static>)>,
    height: f32,
) -> Response {
    let ink = ui.visuals().text_color();
    let font = FontId::proportional(12.0);
    let layout = |text: String| ui.painter().layout_no_wrap(text, font.clone(), ink);
    let heading = if scale.unit().is_empty() {
        title.to_owned()
    } else {
        format!("{title} [{}]", scale.unit())
    };
    let heading = layout(heading);
    let marks: Vec<_> = (scale.ticks((height / 28.0) as usize).into_iter())
        .map(|t| (t.position, layout(t.label)))
        .collect();
    let notes: Vec<_> = (notes.into_iter())
        .map(|(sign, word)| (sign, layout(say(ui.ctx(), word).into_owned())))
        .collect();
    let wide = |list: &mut dyn Iterator<Item = f32>| list.fold(0.0_f32, f32::max);
    let width = (BAR + 10.0 + wide(&mut marks.iter().map(|(_, g)| g.size().x)))
        .max(BAR + 6.0 + wide(&mut notes.iter().map(|(_, g)| g.size().x)))
        .max(heading.size().x);
    // A sign without its name says nothing: the ramp keeps two lines, and the rest is added.
    let height = height.max(LINE * (4 + notes.len()) as f32);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect.expand(1.0));
    painter.galley(rect.min, heading, ink);
    let below = rect.bottom() - LINE * notes.len() as f32;
    let bar = Rect::from_min_max(
        rect.min + vec2(0.0, LINE + 8.0),
        pos2(
            rect.left() + BAR,
            (below - 8.0).max(rect.top() + LINE + 9.0),
        ),
    );
    painter.add(Shape::mesh(gradient(bar, scale)));
    let at = |position: f32| bar.bottom() - position * bar.height();
    for level in levels(scale) {
        let y = at(level);
        let line = [pos2(bar.left(), y), pos2(bar.right(), y)];
        painter.line_segment(line, Stroke::new(1.0, Color32::from_black_alpha(150)));
    }
    painter.rect_stroke(bar, 0.0, Stroke::new(1.0, ink), StrokeKind::Outside);
    for (position, text) in marks {
        let y = at(position);
        let tick = [pos2(bar.right(), y), pos2(bar.right() + 4.0, y)];
        painter.line_segment(tick, Stroke::new(1.0, ink));
        let place = Align2::LEFT_CENTER.anchor_size(pos2(bar.right() + 7.0, y), text.size());
        painter.galley(place.min, text, ink);
    }
    for (i, (sign, text)) in notes.into_iter().enumerate() {
        let top = below + LINE * i as f32;
        let swatch = Rect::from_min_size(pos2(rect.left(), top + 2.0), vec2(BAR, LINE - 4.0));
        sign.paint(&painter.with_clip_rect(swatch), swatch);
        painter.galley(pos2(swatch.right() + 6.0, top), text, ink);
    }
    response
}

#[cfg(not(feature = "legend"))]
fn gradient(bar: Rect, scale: &ColorScale) -> Mesh {
    let mut mesh = Mesh::default();
    let steps = 128_u32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let [r, g, b] = scale.palette().color(t);
        let y = bar.bottom() - t * bar.height();
        for x in [bar.left(), bar.right()] {
            mesh.colored_vertex(pos2(x, y), Color32::from_rgb(r, g, b));
        }
        if i > 0 {
            let k = 2 * i;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    mesh
}

/// Where the lines of equal value cross the bar.
fn levels(scale: &ColorScale) -> Vec<f32> {
    // Closer than 60 the lines would hide the colours.
    let levels = scale.isoline_levels(60).into_iter();
    let place = |v| match scale.position(v) {
        Position::At(at) => Some(at),
        _ => None,
    };
    levels.filter_map(place).collect()
}

/// How a value that has no colour of its own is drawn, as field.frag does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sign {
    Below([u8; 3]),
    Above([u8; 3]),
    NotPositive,
    Masked,
    /// Not drawn on a surface that shows its values.
    Missing,
    NotFinite,
}

fn full_notes(scale: &ColorScale, stats: &Stats) -> Vec<(Sign, ViewWord<'static>)> {
    let mut notes = notes(scale, stats);
    if stats.missing > 0 {
        notes.push((Sign::Missing, SceneWord::NoValue(Validity::Missing).into()));
    }
    notes
}

fn notes(scale: &ColorScale, stats: &Stats) -> Vec<(Sign, ViewWord<'static>)> {
    let mut notes = Vec::new();
    if let Some((least, most)) = stats.bounds
        && !matches!(scale.mapping(), Mapping::Cyclic { .. })
    {
        let least = if scale.mapping() == Mapping::Log {
            let least = [stats.smallest_positive, stats.swings_down_to];
            (least.into_iter().flatten()).fold(f32::INFINITY, f32::min)
        } else {
            least
        };
        if scale.position(most) == Position::Above {
            notes.push((Sign::Above(scale.palette().color(1.0)), Word::Above.into()));
        }
        // A swing that gets down to 0 passes everything below a logarithmic scale.
        if matches!(
            scale.position(least),
            Position::Below | Position::NotPositive
        ) {
            notes.push((Sign::Below(scale.palette().color(0.0)), Word::Below.into()));
        }
    }
    if scale.mapping() == Mapping::Log && stats.non_positive > 0 {
        notes.push((Sign::NotPositive, Word::NotPositive.into()));
    }
    if stats.masked > 0 {
        notes.push((Sign::Masked, SceneWord::NoValue(Validity::Masked).into()));
    }
    if stats.not_finite > 0 {
        notes.push((
            Sign::NotFinite,
            SceneWord::NoValue(Validity::NotFinite).into(),
        ));
    }
    notes
}

impl Sign {
    pub(crate) fn paint(self, painter: &egui::Painter, r: Rect) {
        let gray = |v: f32| Color32::from_gray((v * 255.0) as u8);
        let slanted = |up: bool, every: f32, stroke: Stroke| {
            let mut x = r.left() - r.height();
            while x < r.right() {
                let (a, b): (Pos2, Pos2) = if up {
                    (pos2(x, r.bottom()), pos2(x + r.height(), r.top()))
                } else {
                    (pos2(x, r.top()), pos2(x + r.height(), r.bottom()))
                };
                painter.line_segment([a, b], stroke);
                x += every;
            }
        };
        match self {
            Self::Below([red, green, blue]) | Self::Above([red, green, blue]) => {
                painter.rect_filled(r, 0.0, Color32::from_rgb(red, green, blue));
                let light =
                    0.2126 * f32::from(red) + 0.7152 * f32::from(green) + 0.0722 * f32::from(blue);
                let line = if light > 127.0 {
                    Color32::from_black_alpha(180)
                } else {
                    Color32::from_white_alpha(180)
                };
                let above = matches!(self, Self::Above(_));
                slanted(above, 7.0, Stroke::new(2.0, line));
            }
            Self::NotPositive => {
                painter.rect_filled(r, 0.0, gray(0.62));
                for y in [2.5, 7.5] {
                    let line = [pos2(r.left(), r.top() + y), pos2(r.right(), r.top() + y)];
                    painter.line_segment(line, Stroke::new(2.5, gray(0.45)));
                }
            }
            Self::Masked => {
                painter.rect_filled(r, 0.0, gray(0.30));
                slanted(true, 6.0, Stroke::new(1.5, gray(0.42)));
            }
            Self::Missing => {
                painter.rect_filled(r, 0.0, Color32::from_rgb(38, 97, 199));
                slanted(
                    false,
                    5.0,
                    Stroke::new(2.0, Color32::from_rgb(143, 184, 255)),
                );
            }
            Self::NotFinite => {
                painter.rect_filled(r, 0.0, Color32::from_rgb(255, 0, 191));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_field::{Cycle, Reading, Samples, TimeSign};

    #[test]
    fn a_legend_names_only_what_the_samples_have() {
        let stats = |v: Vec<f32>| Stats::of(Samples::new(v).iter());
        let texts = |scale: &ColorScale, v| {
            let list = notes(scale, &stats(v)).into_iter();
            list.map(|(_, word)| word.to_string()).collect::<Vec<_>>()
        };
        let linear = ColorScale::linear(0.0, 1.0).unwrap();
        assert_eq!(texts(&linear, vec![0.0, 1.0]), [""; 0]);
        assert_eq!(texts(&linear, vec![-0.1, 2.0]), ["above", "below"]);
        assert_eq!(texts(&linear, vec![0.5, f32::NAN]), ["not a number"]);
        let log = ColorScale::log(1.0, 10.0).unwrap();
        assert_eq!(texts(&log, vec![0.0, 2.0]), ["zero or less"]);
        assert_eq!(texts(&log, vec![0.5, 2.0]), ["below"]);
        // PV-FIELD-2.7: at some moments of a swing there are values below the scale.
        let swings = Cycle::number(&Samples::new(vec![[5.0, 0.0]]), TimeSign::Plus);
        let list = notes(&log, &swings.stats()).into_iter();
        let texts: Vec<_> = list.map(|(_, word)| word.to_string()).collect();
        assert_eq!(texts, ["below", "zero or less"]);
    }

    /// PV-FIELD-34.1: a line goes on where its magnitude is missing, and a surface does not.
    #[test]
    fn what_is_drawn_without_data_has_a_sign_in_the_legend() {
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let readings = [Reading::Value(0.5), Reading::None(Validity::Missing)];
        let stats = Stats::of(readings);
        assert_eq!(notes(&scale, &stats), []);
        let full = full_notes(&scale, &stats);
        assert_eq!(full.len(), 1);
        assert_eq!(full[0].0, Sign::Missing);
        assert_eq!(full[0].1.to_string(), "no data");
    }

    #[test]
    fn isolines_on_the_bar_lie_where_the_values_do() {
        let scale = ColorScale::linear(-1.0, 3.0).unwrap();
        assert_eq!(levels(&scale), [0.0; 0]);
        let scale = scale.with_isolines(Some(1.0)).unwrap();
        assert_eq!(levels(&scale), [0.0, 0.25, 0.5, 0.75, 1.0]);
    }
}
