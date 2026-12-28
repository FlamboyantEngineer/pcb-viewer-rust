//! Writes small IGES files.

use std::fmt::Write as _;

pub type P = [f64; 3];

struct Entity {
    kind: i64,
    form: i64,
    fields: String,
    matrix: usize,
    color: i64,
    is_hidden: bool,
}

/// An IGES file in the making. Entities are named by the number of their first directory card.
pub struct Iges {
    entities: Vec<Entity>,
    /// The number and the name of the unit.
    pub unit: (u32, &'static str),
    /// The size in the file over the real one.
    pub size: f64,
}

/// The faces of a shell as outlines to the left about their normals, seen from outside.
pub type Faces = Vec<(P, Vec<P>)>;

/// The faces of a block.
pub fn block([a, b, c]: P, [x, y, z]: P) -> Faces {
    vec![
        (
            [0.0, 0.0, -1.0],
            vec![[a, b, c], [a, y, c], [x, y, c], [x, b, c]],
        ),
        (
            [0.0, 0.0, 1.0],
            vec![[a, b, z], [x, b, z], [x, y, z], [a, y, z]],
        ),
        (
            [0.0, -1.0, 0.0],
            vec![[a, b, c], [x, b, c], [x, b, z], [a, b, z]],
        ),
        (
            [0.0, 1.0, 0.0],
            vec![[a, y, c], [a, y, z], [x, y, z], [x, y, c]],
        ),
        (
            [-1.0, 0.0, 0.0],
            vec![[a, b, c], [a, b, z], [a, y, z], [a, y, c]],
        ),
        (
            [1.0, 0.0, 0.0],
            vec![[x, b, c], [x, y, c], [x, y, z], [x, b, z]],
        ),
    ]
}

/// The texts of all items, one after the other.
fn each<T>(items: &[T], write: impl Fn(&T) -> String) -> String {
    let texts: Vec<String> = items.iter().map(write).collect();
    texts.concat()
}

/// Entities behind others in a list.
pub fn list(ids: &[usize]) -> String {
    each(ids, |id| format!(",{id}"))
}

fn card(body: &str, section: char, number: usize) -> String {
    format!("{body:<72}{section}{number:>7}\n")
}

/// The text of a file as its sections hold it.
pub fn text(of: &str) -> String {
    format!("{}H{of}", of.len())
}

impl Iges {
    pub fn new() -> Self {
        Self {
            entities: Vec::new(),
            unit: (2, "MM"),
            size: 1.0,
        }
    }

    pub fn add(&mut self, kind: i64, form: i64, fields: &str) -> usize {
        self.entities.push(Entity {
            kind,
            form,
            fields: fields.to_owned(),
            matrix: 0,
            color: 0,
            is_hidden: false,
        });
        2 * self.entities.len() - 1
    }

    fn entity(&mut self, id: usize) -> &mut Entity {
        &mut self.entities[id / 2]
    }

    /// A colour in percent.
    pub fn paint(&mut self, id: usize, [r, g, b]: P) {
        let color = self.add(314, 0, &format!("{r},{g},{b}"));
        self.entity(id).color = -(color as i64);
    }

    pub fn hide(&mut self, id: usize) {
        self.entity(id).is_hidden = true;
    }

    /// Turns an entity by the rows of a matrix, then moves it.
    pub fn place(&mut self, id: usize, [x, y, z]: [P; 3], by: P) {
        let row = |r: P, by: f64| format!("{},{},{},{by}", r[0], r[1], r[2]);
        let rows = [row(x, by[0]), row(y, by[1]), row(z, by[2])].join(",");
        self.entity(id).matrix = self.add(124, 0, &rows);
    }

    pub fn line(&mut self, [a, b, c]: P, [x, y, z]: P) -> usize {
        self.add(110, 0, &format!("{a},{b},{c},{x},{y},{z}"))
    }

    /// A circle about the Z axis, to the left.
    pub fn circle(&mut self, [x, y, z]: P, r: f64) -> usize {
        let start = format!("{},{y}", x + r);
        self.add(100, 0, &format!("{z},{x},{y},{start},{start}"))
    }

    pub fn joined(&mut self, curves: &[usize]) -> usize {
        self.add(102, 0, &format!("{}{}", curves.len(), list(curves)))
    }

    pub fn outline(&mut self, points: &[P]) -> usize {
        let next = points.iter().cycle().skip(1);
        let sides: Vec<usize> = (points.iter().zip(next))
            .map(|(a, b)| self.line(*a, *b))
            .collect();
        self.joined(&sides)
    }

    pub fn plane(&mut self, n: P, at: P) -> usize {
        let d = n[0] * at[0] + n[1] * at[1] + n[2] * at[2];
        self.add(108, 0, &format!("{},{},{},{d},0", n[0], n[1], n[2]))
    }

    /// A trimmed surface: the first curve is around it, the others are around openings.
    pub fn trimmed(&mut self, surface: usize, curves: &[usize]) -> usize {
        let own = |curve: &usize| self.add(142, 0, &format!("1,{surface},0,{curve},2"));
        let loops: Vec<usize> = curves.iter().map(own).collect();
        let (outer, inner) = (loops[0], &loops[1..]);
        let fields = format!("{surface},1,{},{outer}{}", inner.len(), list(inner));
        self.add(144, 0, &fields)
    }

    /// Loose faces, each with lines of its own. Their ids.
    pub fn loose(&mut self, faces: &[(P, Vec<P>)]) -> Vec<usize> {
        let mut out = Vec::new();
        for (normal, points) in faces {
            let surface = self.plane(*normal, points[0]);
            let curve = self.outline(points);
            out.push(self.trimmed(surface, &[curve]));
        }
        out
    }

    /// A shell whose faces share their edges.
    pub fn shell(&mut self, faces: &[(P, Vec<P>)]) -> usize {
        let mut corners: Vec<P> = Vec::new();
        let mut sides: Vec<[usize; 2]> = Vec::new();
        let mut loops = Vec::new();
        for (_, points) in faces {
            let mut at = Vec::new();
            for p in points {
                let known = corners
                    .iter()
                    .position(|c| c.map(f64::to_bits) == p.map(f64::to_bits));
                at.push(known.unwrap_or_else(|| {
                    corners.push(*p);
                    corners.len() - 1
                }));
            }
            let mut own = Vec::new();
            for (i, from) in at.iter().enumerate() {
                let to = at[(i + 1) % at.len()];
                let known = sides
                    .iter()
                    .position(|s| *s == [*from, to] || *s == [to, *from]);
                let side = known.unwrap_or_else(|| {
                    sides.push([*from, to]);
                    sides.len() - 1
                });
                own.push((side + 1, usize::from(sides[side][0] == *from)));
            }
            loops.push(own);
        }
        let points = each(&corners, |[x, y, z]| format!(",{x},{y},{z}"));
        let vertices = self.add(502, 1, &format!("{}{points}", corners.len()));
        let mut edges = sides.len().to_string();
        for [a, b] in &sides {
            let curve = self.line(corners[*a], corners[*b]);
            let _ = write!(edges, ",{curve},{vertices},{},{vertices},{}", a + 1, b + 1);
        }
        let edges = self.add(504, 1, &edges);
        let mut shell = faces.len().to_string();
        for ((normal, points), own) in faces.iter().zip(loops) {
            let mut fields = own.len().to_string();
            for (side, along) in own {
                let _ = write!(fields, ",0,{edges},{side},{along},0");
            }
            let around = self.add(508, 1, &fields);
            let surface = self.plane(*normal, points[0]);
            let face = self.add(510, 1, &format!("{surface},1,1,{around}"));
            let _ = write!(shell, ",{face},1");
        }
        self.add(514, 1, &shell)
    }

    /// The file.
    pub fn file(&self) -> String {
        let mut out = card("a test", 'S', 1);
        let (number, unit) = self.unit;
        let head = [
            format!(",,{},{},", text("part"), text("part.igs")),
            format!("{},{},32,38,6,308,15,,", text("made"), text("made")),
            format!("{},{number},{},1,0.1,,1E-5,;", self.size, text(unit)),
        ];
        for (i, line) in head.iter().enumerate() {
            out += &card(line, 'G', i + 1);
        }
        let mut parameters = String::new();
        let mut last = 0;
        let mut directory = String::new();
        for (i, e) in self.entities.iter().enumerate() {
            let id = 2 * i + 1;
            let all = format!("{},{};", e.kind, e.fields);
            let bytes = all.as_bytes().chunks(64);
            let (first, count) = (last + 1, bytes.len());
            for part in bytes {
                last += 1;
                let part = str::from_utf8(part).expect("ASCII");
                parameters += &card(&format!("{part:<64}{id:>8}"), 'P', last);
            }
            let status = if e.is_hidden { "01000000" } else { "00000000" };
            let (kind, zero) = (e.kind, 0);
            let fields = [
                kind,
                first as i64,
                zero,
                zero,
                zero,
                zero,
                e.matrix as i64,
                zero,
            ];
            let fields = each(&fields, |v| format!("{v:>8}"));
            directory += &card(&format!("{fields}{status}"), 'D', id);
            let fields = [kind, zero, e.color, count as i64, e.form];
            let fields = each(&fields, |v| format!("{v:>8}"));
            directory += &card(&fields, 'D', id + 1);
        }
        out += &directory;
        out += &parameters;
        let counts = format!(
            "S{:>7}G{:>7}D{:>7}P{last:>7}",
            1,
            head.len(),
            2 * self.entities.len()
        );
        out + &card(&counts, 'T', 1)
    }
}
