//! Finds writing on a model by its form: letters stand in a row, are about equally high, differ
//! from each other and are shallow. Contacts, ribs and holes stand in rows too, but look alike or
//! are plain rectangles and circles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;

use ecad_model::sets::Sets;

use super::skin::{Skin, area};
use super::{Form, MarkKind, Vec3, plane_of};
use crate::math::{cross, dot, length, normalize, scaled, sub};
use crate::nearest::{Box3, Soup};

/// Something small that stands on, sinks into or lies on a face, or lies loose.
struct Glyph {
    faces: BTreeSet<usize>,
    /// The face around it, and the outline in it.
    host: Option<(usize, usize)>,
    normal: Vec3,
    /// Along the normal from the plane it is on: below 0 for what is sunk in.
    lowest: f64,
    highest: f64,
    /// The points of its outline.
    line: Vec<Vec3>,
    is_plain: bool,
    is_cross: bool,
    /// The place of its plane along the normal.
    level: f64,
    /// What two pieces of one shape have in common: the diagonal and the length of the outline, the root of the
    /// area, and [`spread`].
    form: [f64; 4],
}

/// What was found, before it has an id.
pub(super) struct Found {
    pub kind: MarkKind,
    pub form: Form,
    /// The letters or pieces.
    pub count: usize,
    pub width: f64,
    pub height: f64,
    pub depth: f64,
    pub normal: Vec3,
    pub is_recommended: bool,
    pub faces: BTreeSet<usize>,
    /// The outlines to close: a face and one of its rings.
    pub hosts: Vec<(usize, usize)>,
}

#[cfg(feature = "step")]
impl Found {
    /// The same by the entities of a STEP file.
    pub fn in_step(&self, skin: &Skin, id: String) -> crate::step::Removal {
        let hosts = self.hosts.iter().map(|&(face, ring)| {
            let face = &skin.faces[face];
            let edges = face.rings[ring].edges.iter();
            (face.id, edges.map(|e| skin.edge_ids[*e]).collect())
        });
        crate::step::Removal {
            id,
            faces: self.faces.iter().map(|f| skin.faces[*f].id).collect(),
            hosts: hosts.collect(),
        }
    }
}

/// Fewest letters of a row that is taken for writing. Two could be `ON` of a switch or a pin number.
const LETTERS: usize = 3;
/// Widest gap between two letters of a word, in heights of the higher one.
const GAP: f64 = 0.75;
/// Deepest letter, in heights.
const DEEP: f64 = 0.6;
/// Farthest a sign beside writing is from it, in heights of the letters.
const BESIDE: f64 = 2.0;
/// How far apart two faces may be to lie in one plane, mm.
const LEVEL_MM: f64 = 0.03;
/// How far a surface may end beside a point and still be under it, mm.
const ASIDE_MM: f64 = 1e-3;
/// Most groups of faces looked at behind one outline: a letter with its counters has a few.
const BEHIND: usize = 24;
/// Most pieces looked at in one plane. A plate with more holes than that has no writing to find.
const MANY: usize = 4000;

pub(super) fn find(skin: &Skin) -> Vec<Found> {
    let glyphs = glyphs(skin);
    // By plane: which way it faces, and how high it is.
    let mut planes: Vec<Vec<usize>> = Vec::new();
    let mut order: Vec<usize> = (0..glyphs.len()).collect();
    order.sort_by(|a, b| glyphs[*a].level.total_cmp(&glyphs[*b].level));
    let mut open: HashMap<[i64; 3], usize> = HashMap::new();
    // On a round face each letter looks another way, and all of them go together.
    let mut round: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for g in order {
        let glyph = &glyphs[g];
        if let Some((host, _)) = glyph.host.filter(|(f, _)| skin.faces[*f].flat.is_none()) {
            round.entry(host).or_default().push(g);
            continue;
        }
        let key = glyph.normal.map(|v| (v * 50.0).round() as i64);
        let near = |plane: &&usize| {
            let last = planes[**plane].last().map(|l| glyphs[*l].level);
            last.is_some_and(|l| glyph.level - l <= LEVEL_MM)
        };
        if let Some(&plane) = open.get(&key).filter(near) {
            planes[plane].push(g);
        } else {
            open.insert(key, planes.len());
            planes.push(vec![g]);
        }
    }
    planes.extend(round.into_values());
    let mut out = Vec::new();
    let around = Around::new(skin);
    for plane in planes.iter().filter(|p| p.len() <= MANY) {
        in_plane(&glyphs, plane, &around, &mut out);
    }
    // A letter within something that goes as a whole goes with it.
    let mut at = 0;
    let whole = out.iter().map(|f| f.faces.clone()).collect::<Vec<_>>();
    out.retain(|f| {
        at += 1;
        !(whole.iter().enumerate())
            .any(|(i, w)| i + 1 != at && f.faces.len() < w.len() && f.faces.is_subset(w))
    });
    out
}

/// Farthest that loose writing is from the surface that it is written on, mm.
const ABOVE_MM: f64 = 0.1;
/// Deepest that loose writing goes into that surface, mm. What is set in deeper is held by it, as the terminals of a
/// package without leads are.
const SUNK_MM: f64 = 0.05;

/// The triangles of a model, to find the surfaces that something loose is beside.
struct Around<'a> {
    skin: &'a Skin,
    soup: Soup,
    /// The face of each triangle.
    face_of: Vec<usize>,
}

impl<'a> Around<'a> {
    fn new(skin: &'a Skin) -> Self {
        let all = || {
            (skin.faces.iter().enumerate())
                .flat_map(|(f, face)| face.triangles.iter().map(move |t| (f, *t)))
        };
        Self {
            skin,
            soup: Soup::new(all().map(|(_, t)| t)),
            face_of: all().map(|(f, _)| f).collect(),
        }
    }

    /// Whether `is_it` holds for a surface across `normal` that is above or below a point by `reach` at most and not
    /// one of the faces `own`. It gets the height above the point and whether the surface faces along `normal`.
    fn any(
        &self,
        p: Vec3,
        normal: Vec3,
        reach: f64,
        own: &BTreeSet<usize>,
        is_it: impl Fn(f64, bool) -> bool,
    ) -> bool {
        let ends = [-reach, reach].map(|by| [0, 1, 2].map(|k| p[k] + by * normal[k]));
        let (lo, hi) = super::bounds(ends.into_iter());
        let meets = |(from, to): &Box3| {
            (0..3).all(|k| from[k] <= hi[k] + ASIDE_MM && lo[k] - ASIDE_MM <= to[k])
        };
        let found = self.soup.search(meets, |t, i| {
            let face = self.face_of[i];
            let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
            let along = dot(n, normal);
            if own.contains(&face) || along.abs() < 0.9 * length(n) || along == 0.0 {
                return ControlFlow::Continue(());
            }
            let up = dot(sub(t[0], p), n) / along;
            let q = [0, 1, 2].map(|k| p[k] + up * normal[k]);
            let near = crate::nearest::on_triangle(q, t);
            let is_along = dot(self.skin.faces[face].flat.unwrap_or(n), normal) > 0.0;
            if up.abs() <= reach && length(sub(near, q)) < ASIDE_MM && is_it(up, is_along) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        found.is_break()
    }

    /// Whether loose pieces lie on another surface, as writing does. The legs of a part, which can look
    /// like letters from the side, stand beside its body instead.
    fn holds(&self, found: &Found) -> bool {
        let mut pieces = 0;
        let mut lying = 0;
        let faces = found.faces.iter();
        for p in faces.filter_map(|f| self.middle(*f, found.normal)) {
            pieces += 1;
            let reach = found.depth + ABOVE_MM;
            lying += usize::from(self.any(p, found.normal, reach, &found.faces, |_, _| true));
        }
        pieces > 0 && lying * 3 >= pieces * 2
    }

    /// The middle of the largest triangle of a flat face that lies across `normal`, such as the top of a letter.
    fn middle(&self, face: usize, normal: Vec3) -> Option<Vec3> {
        let face = &self.skin.faces[face];
        face.flat.filter(|n| dot(*n, normal).abs() > 0.99)?;
        let size = |t: &[Vec3; 3]| area(std::slice::from_ref(t));
        let t = (face.triangles.iter()).max_by(|a, b| size(a).total_cmp(&size(b)))?;
        Some([0, 1, 2].map(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0))
    }

    /// Whether something loose is set into a face deeper than [`SUNK_MM`]: the piece that is, or the pocket that
    /// another piece fills or covers.
    fn is_set_in(&self, glyph: &Glyph) -> bool {
        let size = depth(glyph);
        if size <= SUNK_MM {
            return false;
        }
        if glyph.host.is_some() {
            let is_filled = |f: &usize| {
                let Some(p) = self.middle(*f, glyph.normal) else {
                    return false;
                };
                // On the floor of the pocket stands the underside of the other piece.
                let is_stood_on =
                    || self.any(p, glyph.normal, LEVEL_MM, &glyph.faces, |_, along| !along);
                // Of some terminals only the side that is seen is there, and closes the mouth of the pocket. On the
                // other sides of a part that is writing filled with paint.
                let deep = glyph.level - dot(p, glyph.normal);
                let is_covered = || {
                    let reach = deep + LEVEL_MM;
                    let is_mouth = |up: f64, _| (up - deep).abs() <= LEVEL_MM;
                    self.any(p, glyph.normal, reach, &BTreeSet::from([*f]), is_mouth)
                };
                is_stood_on() || (glyph.normal[2] < -0.9 && deep > SUNK_MM && is_covered())
            };
            return glyph.lowest < 0.0 && glyph.faces.iter().any(is_filled);
        }
        // Along most of its outline the surface around it is higher than its underside.
        let corners = corners(&glyph.line);
        let at = |p: &&Vec3| {
            let up = dot(**p, glyph.normal) - glyph.level - glyph.lowest;
            let is_higher = |by: f64, is_along: bool| {
                let below = if is_along { up + by } else { size - up - by };
                below > SUNK_MM && below <= size + LEVEL_MM
            };
            let reach = size + LEVEL_MM;
            self.any(**p, glyph.normal, reach, &glyph.faces, is_higher)
        };
        corners.iter().filter(at).count() * 2 > corners.len()
    }
}

/// A piece as it lies in a plane, turned so that a row runs along X.
#[derive(Clone, Copy)]
struct Tile {
    glyph: usize,
    lo: [f64; 2],
    hi: [f64; 2],
}

impl Tile {
    fn size(&self, k: usize) -> f64 {
        self.hi[k] - self.lo[k]
    }

    /// How far another one is away along an axis; below 0 when they overlap.
    fn gap(&self, other: &Self, k: usize) -> f64 {
        self.lo[k].max(other.lo[k]) - self.hi[k].min(other.hi[k])
    }

    fn join(self, other: &Self) -> Self {
        Self {
            glyph: self.glyph,
            lo: [0, 1].map(|k| self.lo[k].min(other.lo[k])),
            hi: [0, 1].map(|k| self.hi[k].max(other.hi[k])),
        }
    }
}

/// The directions that a row can run in, degrees: along the edges of the part first.
const TURNS: [f64; 12] = [
    0.0, 90.0, 45.0, 135.0, 30.0, 60.0, 120.0, 150.0, 15.0, 75.0, 105.0, 165.0,
];

fn in_plane(glyphs: &[Glyph], plane: &[usize], around: &Around, out: &mut Vec<Found>) {
    let sum = plane.iter().fold([0.0; 3], |s: Vec3, g| {
        [0, 1, 2].map(|k| s[k] + glyphs[*g].normal[k])
    });
    if length(sum) < 1e-9 {
        // All around a face: no way to look at them side by side.
        return;
    }
    let normal = normalize(sum);
    let steepest = (0..3).max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()));
    let side = if steepest == Some(0) {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let y = normalize(cross(normal, side));
    let x = cross(y, normal);
    // Along a row that is turned by so many degrees, and across it.
    let axes_at = |turn: f64| {
        let (s, c) = turn.to_radians().sin_cos();
        [
            [0, 1, 2].map(|k| c * x[k] + s * y[k]),
            [0, 1, 2].map(|k| c * y[k] - s * x[k]),
        ]
    };
    let mut left: BTreeSet<usize> = plane.iter().copied().collect();
    let mut rows: Vec<(f64, Vec<Tile>, Tile)> = Vec::new();
    if left.len() >= LETTERS {
        let tiles_at = |turn: f64, of: &BTreeSet<usize>| -> Vec<Tile> {
            let axes = axes_at(turn);
            of.iter().map(|&g| tile(&glyphs[g], g, axes)).collect()
        };
        // The direction of the text is the one with long and low rows: seen askew, letters still
        // stand side by side, but in a higher box.
        while left.len() >= LETTERS {
            let fit = |rows: &[Row]| -> f64 {
                let of = |(tiles, whole): &Row| (tiles.len() as f64).powi(2) / whole.size(1);
                rows.iter().map(of).sum()
            };
            let best = (TURNS.iter().rev())
                .map(|&turn| (turn, rows_of(glyphs, &tiles_at(turn, &left))))
                .max_by(|(_, a), (_, b)| fit(a).total_cmp(&fit(b)));
            let Some((turn, found)) = best.filter(|(_, rows)| !rows.is_empty()) else {
                break;
            };
            for (tiles, whole) in found {
                for t in &tiles {
                    left.remove(&t.glyph);
                }
                rows.push((turn, tiles, whole));
            }
        }
    }
    let mut signs: BTreeSet<usize> = BTreeSet::new();
    let sign = |g: usize, is_recommended: bool, own: &Tile| {
        let sign = found(glyphs, &[g], MarkKind::Sign, is_recommended, own);
        (sign.form != Form::Loose || around.holds(&sign)).then_some(sign)
    };
    for (turn, tiles, whole) in &rows {
        let ids: Vec<usize> = tiles.iter().map(|t| t.glyph).collect();
        let mut writing = found(glyphs, &ids, MarkKind::Writing, true, whole);
        if writing.form == Form::Loose && !around.holds(&writing) {
            continue;
        }
        let set_in = ids.iter().filter(|g| around.is_set_in(&glyphs[**g]));
        writing.is_recommended = set_in.count() * 3 <= ids.len();
        let is_recommended = writing.is_recommended;
        out.push(writing);
        let axes = axes_at(*turn);
        let height = whole.size(1);
        for &g in &left {
            let own = tile(&glyphs[g], g, axes);
            let is_near = (0..2).all(|k| own.gap(whole, k) <= BESIDE * height);
            let is_large = own.size(0).max(own.size(1)) <= 4.0 * height.max(whole.size(0));
            if is_near && is_large && is_sign(&glyphs[g]) && !signs.contains(&g) {
                signs.insert(g);
                let is_recommended = is_recommended && !around.is_set_in(&glyphs[g]);
                out.extend(sign(g, is_recommended, &own));
            }
        }
    }
    // The shapes that are there more than once are part of the design.
    let alike = |g: usize| {
        let same = |o: &&usize| **o != g && looks_like(&glyphs[g], &glyphs[**o]);
        plane.iter().any(|o| same(&o))
    };
    for &g in left.iter().filter(|g| !signs.contains(g)) {
        if is_sign(&glyphs[g]) && !alike(g) {
            let own = tile(&glyphs[g], g, [x, y]);
            out.extend(sign(g, false, &own));
        }
    }
}

fn tile(glyph: &Glyph, at: usize, axes: [Vec3; 2]) -> Tile {
    let mut out = Tile {
        glyph: at,
        lo: [f64::INFINITY; 2],
        hi: [f64::NEG_INFINITY; 2],
    };
    for p in &glyph.line {
        for (k, axis) in axes.iter().enumerate() {
            let v = dot(*p, *axis);
            out.lo[k] = out.lo[k].min(v);
            out.hi[k] = out.hi[k].max(v);
        }
    }
    out
}

/// Letters in a row, and the box around them.
type Row = (Vec<Tile>, Tile);

/// The rows of letters along X.
fn rows_of(glyphs: &[Glyph], tiles: &[Tile]) -> Vec<Row> {
    let mut group = Sets::new(tiles.len());
    let mut sorted: Vec<usize> = (0..tiles.len()).collect();
    sorted.sort_by(|a, b| tiles[*a].lo[0].total_cmp(&tiles[*b].lo[0]));
    let highest = tiles.iter().map(|t| t.size(1)).fold(0.0, f64::max);
    for (n, &i) in sorted.iter().enumerate() {
        for &j in &sorted[n + 1..] {
            let (a, b) = (&tiles[i], &tiles[j]);
            if b.lo[0] - a.hi[0] > GAP * highest {
                break;
            }
            let (small, large) = (a.size(1).min(b.size(1)), a.size(1).max(b.size(1)));
            if a.gap(b, 0) <= GAP * large && -a.gap(b, 1) >= 0.6 * small && small >= 0.5 * large {
                group.join(i, j);
            }
        }
    }
    let mut rows: BTreeMap<usize, Vec<Tile>> = BTreeMap::new();
    for (i, tile) in tiles.iter().enumerate() {
        rows.entry(group.find(i)).or_default().push(*tile);
    }
    let mut out = Vec::new();
    let mut taken = HashSet::new();
    for mut row in rows.into_values().filter(|r| is_writing(glyphs, r)) {
        let around = |row: &[Tile]| row[1..].iter().fold(row[0], Tile::join);
        let whole = around(&row);
        // Dots, accents and hyphens are smaller than letters, and lie among them.
        let height = whole.size(1);
        let inside = tiles.iter().filter(|t| {
            t.lo[0] >= whole.lo[0] - 0.1 * height
                && t.hi[0] <= whole.hi[0] + 0.1 * height
                && t.lo[1] >= whole.lo[1] - 0.3 * height
                && t.hi[1] <= whole.hi[1] + 0.3 * height
                && depth(&glyphs[t.glyph]) <= DEEP * height
        });
        for t in inside {
            if row.iter().all(|r| r.glyph != t.glyph) {
                row.push(*t);
            }
        }
        row.retain(|t| taken.insert(t.glyph));
        if !row.is_empty() {
            let whole = around(&row);
            out.push((row, whole));
        }
    }
    out
}

fn is_writing(glyphs: &[Glyph], row: &[Tile]) -> bool {
    if row.len() < LETTERS {
        return false;
    }
    let of = |t: &Tile| &glyphs[t.glyph];
    let height = row.iter().map(|t| t.size(1)).fold(0.0, f64::max);
    if row.iter().any(|t| depth(of(t)) > DEEP * height) {
        return false;
    }
    let mut widths: Vec<f64> = row.iter().map(|t| t.size(0)).collect();
    widths.sort_by(f64::total_cmp);
    if widths[widths.len() / 2] > 1.7 * height {
        return false;
    }
    // Letters repeat, but not most of them.
    let mut shapes: Vec<(&Tile, usize)> = Vec::new();
    for t in row {
        let same = (shapes.iter_mut()).find(|(s, _)| looks_like(of(s), of(t)));
        match same {
            Some((_, count)) => *count += 1,
            None => shapes.push((t, 1)),
        }
    }
    let most = shapes.iter().map(|s| s.1).max().unwrap_or(0);
    let plain = row.iter().filter(|t| of(t).is_plain).count();
    let distinct = if row.len() == LETTERS { 2 } else { 3 };
    shapes.len() >= distinct.min(row.len()) && most * 3 <= row.len() * 2 && plain * 2 <= row.len()
}

fn depth(g: &Glyph) -> f64 {
    g.highest - g.lowest
}

/// Whether one piece could be a logo: shallow, and with more to it than a rectangle, a circle or a
/// plus, which mark pin 1 and polarity.
fn is_sign(g: &Glyph) -> bool {
    let [size, ..] = g.form;
    !g.is_plain && !g.is_cross && corners(&g.line).len() > 6 && depth(g) <= (0.12 * size).min(0.3)
}

fn looks_like(a: &Glyph, b: &Glyph) -> bool {
    let (a, b) = (a.form, b.form);
    (0..4).all(|k| (a[k] - b[k]).abs() <= 0.02 * a[k].max(b[k]))
}

/// How far a line is from its own middle, as the root of the mean square. It tells an L from a T, which
/// can have the same size, length and area.
fn spread(line: &[Vec3]) -> f64 {
    let pieces = || {
        line.windows(2).map(|p| {
            let middle = [0, 1, 2].map(|k| f64::midpoint(p[0][k], p[1][k]));
            (length(sub(p[1], p[0])), middle)
        })
    };
    let total: f64 = pieces().map(|(long, _)| long).sum();
    if total <= 0.0 {
        return 0.0;
    }
    let sum = pieces().fold([0.0; 3], |s: Vec3, (long, at)| {
        [0, 1, 2].map(|k| s[k] + long * at[k])
    });
    let middle = scaled(sum, 1.0 / total);
    let square =
        |(long, at): (f64, Vec3)| long * (length(sub(at, middle)).powi(2) + long.powi(2) / 12.0);
    (pieces().map(square).sum::<f64>() / total).sqrt()
}

fn found(
    glyphs: &[Glyph],
    ids: &[usize],
    kind: MarkKind,
    is_recommended: bool,
    whole: &Tile,
) -> Found {
    let of = || ids.iter().map(|g| &glyphs[*g]);
    let depth = of().map(depth).fold(0.0, f64::max);
    let sum: f64 = of().map(|g| g.highest + g.lowest).sum();
    let form = if of().all(|g| g.host.is_none()) {
        Form::Loose
    } else if depth < 1e-3 {
        Form::Flat
    } else if sum > 0.0 {
        Form::Raised
    } else {
        Form::Engraved
    };
    let first = ids.first().map(|g| &glyphs[*g]);
    Found {
        kind,
        form,
        count: ids.len(),
        width: whole.size(0),
        height: whole.size(1),
        depth,
        normal: first.map_or([0.0, 0.0, 1.0], |g| g.normal),
        is_recommended,
        faces: of().flat_map(|g| g.faces.iter().copied()).collect(),
        hosts: of().filter_map(|g| g.host).collect(),
    }
}

/// The pieces of a model that could be letters by their size.
fn glyphs(skin: &Skin) -> Vec<Glyph> {
    let (group, members) = skin.groups();
    let count = members.len();
    // Which outlines join two groups.
    let mut links: Vec<(usize, usize, (usize, usize))> = Vec::new();
    let mut at: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (f, face) in skin.faces.iter().enumerate() {
        for (r, ring) in face.rings.iter().enumerate().filter(|(_, r)| r.is_inner) {
            let sides = ring.edges.iter().flat_map(|e| &skin.sides[*e]);
            let others: BTreeSet<usize> = sides.filter(|o| **o != f).map(|o| group[*o]).collect();
            for other in others {
                at[group[f]].push(links.len());
                at[other].push(links.len());
                links.push((group[f], other, (f, r)));
            }
        }
    }
    let areas: Vec<f64> = members
        .iter()
        .map(|m| m.iter().map(|f| skin.faces[*f].area).sum())
        .collect();
    let mut out = Vec::new();
    for &(from, first, host) in &links {
        let Some(behind) = behind(&links, &at, (from, first), host) else {
            continue;
        };
        let own: f64 = behind.iter().map(|g| areas[*g]).sum();
        if own >= areas[from] {
            continue;
        }
        let faces = behind.iter().flat_map(|g| members[*g].iter().copied());
        out.extend(attached(skin, faces.collect(), host));
    }
    // Whole pieces without a host.
    let mut seen = vec![false; count];
    let mut whole: Vec<(f64, BTreeSet<usize>)> = Vec::new();
    for first in 0..count {
        if seen[first] {
            continue;
        }
        seen[first] = true;
        let mut open = vec![first];
        let mut faces = BTreeSet::new();
        let mut size = 0.0;
        while let Some(g) = open.pop() {
            faces.extend(members[g].iter().copied());
            size += areas[g];
            for &(a, b, _) in at[g].iter().map(|l| &links[*l]) {
                for next in [a, b] {
                    if !std::mem::replace(&mut seen[next], true) {
                        open.push(next);
                    }
                }
            }
        }
        whole.push((size, faces));
    }
    let largest = whole.iter().map(|w| w.0).fold(0.0, f64::max);
    for (size, faces) in whole {
        if size < largest {
            out.extend(loose(skin, faces));
        }
    }
    out
}

/// The groups that hang on the rest of the model by one outline alone; `None` when there is another
/// way back, as there is through a hole.
fn behind(
    links: &[(usize, usize, (usize, usize))],
    at: &[Vec<usize>],
    (from, first): (usize, usize),
    host: (usize, usize),
) -> Option<BTreeSet<usize>> {
    let mut out = BTreeSet::from([first]);
    let mut open = vec![first];
    while let Some(g) = open.pop() {
        if g == from || out.len() > BEHIND {
            return None;
        }
        for &(a, b, ring) in at[g].iter().map(|l| &links[*l]) {
            for next in [a, b] {
                if ring != host && next != g && out.insert(next) {
                    open.push(next);
                }
            }
        }
    }
    Some(out)
}

fn attached(skin: &Skin, faces: BTreeSet<usize>, host: (usize, usize)) -> Option<Glyph> {
    let face = &skin.faces[host.0];
    let line = face.rings[host.1].line.clone();
    let normal = face.flat.or_else(|| {
        // On a round face the outline tells which way it looks, and the triangles which way is out.
        let across = plane_of(&line)?;
        let t = face.triangles.first()?;
        let out = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        Some(if dot(across, out) < 0.0 {
            across.map(|v| -v)
        } else {
            across
        })
    })?;
    let level = dot(*line.first()?, normal);
    glyph(skin, faces, Some(host), normal, level, line)
}

fn loose(skin: &Skin, faces: BTreeSet<usize>) -> Option<Glyph> {
    let flat = faces.iter().map(|f| &skin.faces[*f]);
    let face = (flat.filter(|f| f.flat.is_some())).max_by(|a, b| a.area.total_cmp(&b.area))?;
    let mut normal = face.flat?;
    // Either side of it can be the largest, so that both have to give one plane.
    if let Some(v) = normal.iter().rev().find(|v| v.abs() > 0.5)
        && *v < 0.0
    {
        normal = normal.map(|v| -v);
    }
    let line = &(face.rings.iter()).find(|r| !r.is_inner)?.line;
    let points = skin.points(&faces).map(|p| dot(p, normal));
    let level = points.fold(f64::INFINITY, f64::min);
    glyph(skin, faces, None, normal, level, line.clone())
}

fn glyph(
    skin: &Skin,
    faces: BTreeSet<usize>,
    host: Option<(usize, usize)>,
    normal: Vec3,
    level: f64,
    line: Vec<Vec3>,
) -> Option<Glyph> {
    let (mut lowest, mut highest) = (0.0_f64, 0.0_f64);
    for p in skin.points(&faces) {
        let up = dot(p, normal) - level;
        lowest = lowest.min(up);
        highest = highest.max(up);
    }
    let (lo, hi) = super::bounds(line.iter().copied());
    let size = length(sub(hi, lo));
    if size <= 0.02 || highest - lowest > size {
        return None;
    }
    let corners = corners(&line);
    let round = line.windows(2).map(|p| length(sub(p[1], p[0]))).sum();
    let area: f64 = faces.iter().map(|f| skin.faces[*f].area).sum();
    Some(Glyph {
        is_plain: is_plain(&line, &corners),
        is_cross: is_cross(&corners),
        form: [size, round, area.sqrt(), spread(&line)],
        faces,
        host,
        normal,
        lowest,
        highest,
        line,
        level,
    })
}

/// The corners of a closed line without those between two pieces that run on.
fn corners(line: &[Vec3]) -> Vec<Vec3> {
    let points = &line[..line.len().saturating_sub(1)];
    let n = points.len();
    let turns = |i: &usize| {
        let (a, b, c) = (points[(i + n - 1) % n], points[*i], points[(i + 1) % n]);
        let (from, to) = (sub(b, a), sub(c, b));
        length(cross(from, to)) > 0.02 * length(from) * length(to) || dot(from, to) < 0.0
    };
    (0..n).filter(turns).map(|i| points[i]).collect()
}

/// Whether it is no more than a triangle, a rectangle or a circle.
fn is_plain(line: &[Vec3], corners: &[Vec3]) -> bool {
    if corners.len() <= 4 {
        return true;
    }
    let (lo, hi) = super::bounds(line.iter().copied());
    let middle = [0, 1, 2].map(|k| f64::midpoint(lo[k], hi[k]));
    let away = |p: &Vec3| length(sub(*p, middle));
    let far = corners.iter().map(away).fold(0.0, f64::max);
    let near = corners.iter().map(away).fold(f64::INFINITY, f64::min);
    near > 0.93 * far
}

/// Whether it is a plus: twelve corners at right angles, as wide as high.
fn is_cross(corners: &[Vec3]) -> bool {
    let n = corners.len();
    n == 12
        && (0..n).all(|i| {
            let (a, b, c) = (corners[(i + n - 1) % n], corners[i], corners[(i + 1) % n]);
            let (from, to) = (normalize(sub(b, a)), normalize(sub(c, b)));
            dot(from, to).abs() < 0.05
        })
        && {
            // Opposite corners are opposite each other about the middle, as in no letter E or F.
            let sum = corners
                .iter()
                .fold([0.0; 3], |s, p| [0, 1, 2].map(|k| s[k] + p[k]));
            let middle = scaled(sum, 1.0 / n as f64);
            let far = corners.iter().map(|p| length(sub(*p, middle)));
            let far = far.fold(0.0, f64::max);
            (0..n / 2).all(|i| {
                let pair = [corners[i], corners[i + n / 2]];
                let mean = [0, 1, 2].map(|k| f64::midpoint(pair[0][k], pair[1][k]));
                length(sub(mean, middle)) < 0.05 * far
            })
        }
}
