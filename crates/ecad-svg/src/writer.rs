//! A tiny SVG writer working in model coordinates.
//!
//! Model points are Y-up nanometres; SVG user units here are millimetres, Y-down. [`Svg::pt`]
//! does that conversion so the renderers can stay in model terms.

use std::fmt::Write as _;

use ecad_model::geometry::{
    Contour, Coord, Dash, HAlign, PathSegment, Point, Polygon, Shape, Text, VAlign,
    normalize_degrees,
};

/// Converts nanometres to SVG millimetres.
pub fn u(v: Coord) -> f64 {
    v as f64 / 1_000_000.0
}

/// Formats a number compactly.
pub fn n(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

/// Escapes text for XML.
pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// An SVG document under construction.
#[derive(Debug, Default)]
pub struct Svg {
    /// The body, between the opening and closing `svg` tags.
    pub body: String,
}

impl Svg {
    /// The SVG `x y` of a model point.
    pub fn pt(p: Point) -> String {
        format!("{} {}", n(u(p.x)), n(-u(p.y)))
    }

    /// Appends raw markup.
    pub fn raw(&mut self, s: &str) {
        self.body.push_str(s);
    }

    /// Opens a group with attributes.
    pub fn open_group(&mut self, attrs: &str) {
        let _ = write!(self.body, "<g {attrs}>");
    }

    /// Closes a group.
    pub fn close_group(&mut self) {
        self.body.push_str("</g>");
    }

    /// Wraps the body into a complete document with the given view box (model coordinates).
    pub fn finish(self, min: Point, max: Point, background: Option<&str>) -> String {
        let x = u(min.x);
        let y = -u(max.y);
        let w = u(max.x - min.x);
        let h = u(max.y - min.y);
        let bg = background.map_or(String::new(), |c| {
            format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{c}"/>"#,
                n(x),
                n(y),
                n(w),
                n(h)
            )
        });
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}" width="{}mm" height="{}mm">{bg}{}</svg>"#,
            n(x),
            n(y),
            n(w),
            n(h),
            n(w),
            n(h),
            self.body
        )
    }
}

/// SVG path data for a contour.
pub fn contour_d(c: &Contour) -> String {
    let mut d = format!("M{}", Svg::pt(c.start));
    let mut cursor = c.start;
    for seg in &c.segments {
        match *seg {
            PathSegment::Line { to } => {
                let _ = write!(d, "L{}", Svg::pt(to));
            }
            PathSegment::Arc { center, to, sweep } => arc_d(&mut d, cursor, center, to, sweep),
        }
        cursor = seg.end();
    }
    d.push('Z');
    d
}

/// Appends an arc command from `from` to `to` around `center`.
pub fn arc_d(d: &mut String, from: Point, center: Point, to: Point, sweep: f64) {
    let r = n(u(from.distance(center).round() as Coord));
    if sweep.abs() >= 359.99 {
        // A full circle needs two half arcs.
        let opposite = Point::new(2 * center.x - from.x, 2 * center.y - from.y);
        let flag = i32::from(sweep < 0.0);
        let _ = write!(
            d,
            "A{r} {r} 0 0 {flag} {}A{r} {r} 0 0 {flag} {}",
            Svg::pt(opposite),
            Svg::pt(to)
        );
        return;
    }
    let large = i32::from(sweep.abs() > 180.0);
    // Y is flipped, so a counter-clockwise model arc is clockwise in SVG (sweep flag 0).
    let flag = i32::from(sweep < 0.0);
    let _ = write!(d, "A{r} {r} 0 {large} {flag} {}", Svg::pt(to));
}

/// SVG path data for a polygon with holes (use `fill-rule="evenodd"`).
pub fn polygon_d(p: &Polygon) -> String {
    let mut d = contour_d(&p.outline);
    for h in &p.holes {
        d.push_str(&contour_d(h));
    }
    d
}

/// SVG path data for a shape. Open shapes produce open paths.
pub fn shape_d(s: &Shape) -> String {
    match s {
        Shape::Line { start, end } => format!("M{}L{}", Svg::pt(*start), Svg::pt(*end)),
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            let at = |deg: f64| {
                let (sn, cs) = deg.to_radians().sin_cos();
                Point::from_f64(
                    center.x as f64 + *radius as f64 * cs,
                    center.y as f64 + *radius as f64 * sn,
                )
            };
            let from = at(*start_angle);
            let to = at(start_angle + sweep);
            let mut d = format!("M{}", Svg::pt(from));
            arc_d(&mut d, from, *center, to, *sweep);
            d
        }
        Shape::Circle { center, radius } => contour_d(&Contour::circle(*center, *radius)),
        Shape::Ellipse {
            center,
            radius_x,
            radius_y,
            rotation,
        } => {
            let a = Point::new(center.x + radius_x, center.y).rotated(*center, *rotation);
            let b = Point::new(center.x - radius_x, center.y).rotated(*center, *rotation);
            let (rx, ry) = (n(u(*radius_x)), n(u(*radius_y)));
            let rot = n(-rotation);
            format!(
                "M{}A{rx} {ry} {rot} 0 0 {}A{rx} {ry} {rot} 0 0 {}Z",
                Svg::pt(a),
                Svg::pt(b),
                Svg::pt(a)
            )
        }
        Shape::Rect {
            min,
            max,
            corner_radius,
        } => {
            if *corner_radius > 0 {
                rounded_rect_d(*min, *max, *corner_radius)
            } else {
                contour_d(&Contour::rect(*min, *max))
            }
        }
        Shape::Polyline { points } => {
            let mut d = String::new();
            for (i, p) in points.iter().enumerate() {
                let _ = write!(d, "{}{}", if i == 0 { 'M' } else { 'L' }, Svg::pt(*p));
            }
            d
        }
        Shape::Polygon(p) => polygon_d(p),
        Shape::Bezier { points } => format!(
            "M{}C{} {} {}",
            Svg::pt(points[0]),
            Svg::pt(points[1]),
            Svg::pt(points[2]),
            Svg::pt(points[3])
        ),
    }
}

/// Whether a shape is closed and can be filled.
pub fn is_closed(s: &Shape) -> bool {
    matches!(
        s,
        Shape::Circle { .. } | Shape::Ellipse { .. } | Shape::Rect { .. } | Shape::Polygon(_)
    )
}

/// Path data for a rounded rectangle.
pub fn rounded_rect_d(min: Point, max: Point, r: Coord) -> String {
    let r = r.min((max.x - min.x) / 2).min((max.y - min.y) / 2).max(0);
    let rs = n(u(r));
    let p = |x: Coord, y: Coord| Svg::pt(Point::new(x, y));
    format!(
        "M{}L{}A{rs} {rs} 0 0 0 {}L{}A{rs} {rs} 0 0 0 {}L{}A{rs} {rs} 0 0 0 {}L{}A{rs} {rs} 0 0 0 {}Z",
        p(min.x + r, min.y),
        p(max.x - r, min.y),
        p(max.x, min.y + r),
        p(max.x, max.y - r),
        p(max.x - r, max.y),
        p(min.x + r, max.y),
        p(min.x, max.y - r),
        p(min.x, min.y + r),
        p(min.x + r, min.y),
    )
}

/// `stroke-dasharray` for a dash style at a given width (mm).
pub fn dash_array(dash: Dash, width: f64) -> String {
    let w = width.max(0.1);
    match dash {
        Dash::Solid => String::new(),
        Dash::Dash => format!(r#" stroke-dasharray="{} {}""#, n(w * 5.0), n(w * 3.0)),
        Dash::Dot => format!(r#" stroke-dasharray="{} {}""#, n(w * 0.5), n(w * 2.5)),
        Dash::DashDot => format!(
            r#" stroke-dasharray="{} {} {} {}""#,
            n(w * 5.0),
            n(w * 2.5),
            n(w * 0.5),
            n(w * 2.5)
        ),
        Dash::DashDotDot => format!(
            r#" stroke-dasharray="{} {} {} {} {} {}""#,
            n(w * 5.0),
            n(w * 2.5),
            n(w * 0.5),
            n(w * 2.5),
            n(w * 0.5),
            n(w * 2.5)
        ),
    }
}

/// Writes a text element. Text is kept readable: angles that would turn it upside down are
/// turned by 180° with the anchors swapped, as CAD tools draw it.
pub fn text(svg: &mut Svg, t: &Text, color: &str, extra_attrs: &str) {
    if !t.visible || t.text.trim().is_empty() {
        return;
    }
    let mut rot = normalize_degrees(t.rotation);
    let mut h = t.style.h_align;
    let mut v = t.style.v_align;
    if rot > 90.0 + 0.1 && rot <= 270.0 + 0.1 {
        rot = normalize_degrees(rot - 180.0);
        h = match h {
            HAlign::Left => HAlign::Right,
            HAlign::Right => HAlign::Left,
            HAlign::Center => HAlign::Center,
        };
        v = match v {
            VAlign::Top => VAlign::Bottom,
            VAlign::Bottom => VAlign::Top,
            VAlign::Middle => VAlign::Middle,
        };
    }
    let size = u(t.style.height).max(0.05) * 1.4;
    let anchor = match h {
        HAlign::Left => "start",
        HAlign::Center => "middle",
        HAlign::Right => "end",
    };
    let lines: Vec<&str> = t.text.split('\n').collect();
    let line_h = size * 1.15;
    let total = line_h * (lines.len() - 1) as f64;
    // Baseline offset of the first line from the anchor, for each vertical alignment.
    let first = match v {
        VAlign::Top => size * 0.75,
        VAlign::Middle => size * 0.35 - total / 2.0,
        VAlign::Bottom => -total,
    };
    let x = u(t.position.x);
    let y = -u(t.position.y);
    let mut transform = format!("translate({} {})", n(x), n(y));
    if rot.abs() > 1e-6 {
        let _ = write!(transform, " rotate({})", n(-rot));
    }
    if t.style.mirrored {
        transform.push_str(" scale(-1 1)");
    }
    let weight = if t.style.bold {
        r#" font-weight="bold""#
    } else {
        ""
    };
    let style = if t.style.italic {
        r#" font-style="italic""#
    } else {
        ""
    };
    let _ = write!(
        svg.body,
        r#"<text transform="{transform}" font-size="{}" text-anchor="{anchor}" fill="{color}"{weight}{style}{extra_attrs}>"#,
        n(size)
    );
    for (i, line) in lines.iter().enumerate() {
        let _ = write!(
            svg.body,
            r#"<tspan x="0" y="{}">{}</tspan>"#,
            n(first + line_h * i as f64),
            esc(line)
        );
    }
    svg.body.push_str("</text>");
}
