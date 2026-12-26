//! Cuts scenes in steps between frames, and keeps what it has cut.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use ecad_field::geometry::{dot, length, sub};
use ecad_field::{CutLine, Plane, Transform};

use super::bodies::{Body, Kind, Name, bodies, crosses, thickened};
use super::fill::{Piece, carried, fill, lines, pieces, recolor, sheet};
use super::runs::Runs;
use super::{BodyCut, Placed};
use crate::scene3d::{BufferKey, CpuMesh, MeshId, Scene3dData};

/// Triangles that one frame reads before it leaves the rest to the next: a few milliseconds.
const TRIANGLES_PER_FRAME: usize = 300_000;
/// Filling an outline takes as long for each of its corners as reading this many triangles.
const TRIANGLES_PER_CORNER: usize = 8;
/// So many boxes around triangles are looked at in the time that reading a triangle takes.
const BOXES_PER_TRIANGLE: usize = 4;

/// A mesh as it was when it was cut, and whether it was.
type Source = (BufferKey, [u32; 16], bool);

/// A mesh of the scene that was cut. While its buffers are held no other one can have their address, so
/// that the key names them.
struct Found {
    id: MeshId,
    key: BufferKey,
    _vertices: Weak<[f32]>,
    _indices: Weak<[u32]>,
}

/// Which plane of the clip cuts which body.
type Place = (usize, Name);

/// What a plane left of a body. It is shown until the body has a cut in the plane of the frame.
struct Face {
    plane: Plane,
    kind: Kind,
    sources: Vec<Source>,
    /// With the place of the mesh in the body.
    cuts: Vec<(usize, Arc<BodyCut>)>,
    /// The turn in which it was made.
    made: u64,
}

/// A body that is being cut, which may take several frames. It keeps its plane while that of the frame
/// moves on, so that it comes to an end.
struct Job {
    plane: Plane,
    sources: Vec<Source>,
    /// Meshes that are done.
    next: usize,
    lines: Vec<(usize, Vec<CutLine>)>,
    pieces: Option<Vec<Piece>>,
    cuts: Vec<(usize, Arc<BodyCut>)>,
}

impl Job {
    /// Whether it has something that holds in its plane only.
    fn has_cut(&self) -> bool {
        !self.lines.is_empty() || self.pieces.is_some() || !self.cuts.is_empty()
    }
}

/// A body that the plane of a frame crosses.
pub(super) struct Task {
    pub place: Place,
    /// Its index among the bodies of its scene.
    body: usize,
    sources: Vec<Source>,
}

/// The cuts of one scene in the planes of a clip.
#[derive(Default)]
pub(crate) struct Cutter {
    bodies: Arc<Vec<Body>>,
    /// The meshes that `bodies` were found in.
    found_in: Vec<Found>,
    runs: HashMap<BufferKey, Runs>,
    faces: HashMap<Place, Face>,
    jobs: HashMap<Place, Job>,
    turn: u64,
    #[cfg(test)]
    pub(super) searches: u32,
    /// Triangles read.
    #[cfg(test)]
    pub(super) read: usize,
}

fn bits(m: &[f32; 16]) -> [u32; 16] {
    m.map(f32::to_bits)
}

impl Cutter {
    /// The bodies of `scene` cut by `plane`, and whether they are all there. A large scene takes
    /// several calls. Until then a body has the cut that the plane left where it was before, if it only
    /// moved along its normal.
    pub fn cut(&mut self, scene: &Scene3dData, plane: &Plane) -> (Vec<Placed>, bool) {
        self.follow(scene);
        let tasks = self.tasks(scene, 0, plane, &|_, _| true);
        let complete = work(&mut [(self, scene)], &[(0, plane, &tasks)]);
        (self.cuts(scene, plane, &tasks, true), complete)
    }

    /// Finds the bodies of a scene, which stay the same while its meshes do, and forgets what was cut of
    /// others.
    pub(super) fn follow(&mut self, scene: &Scene3dData) {
        let same =
            |(found, m): (&Found, &CpuMesh)| found.id == m.id && found.key == BufferKey::of(m);
        let is_known = self.found_in.len() == scene.meshes.len()
            && self.found_in.iter().zip(&scene.meshes).all(same);
        if is_known {
            return;
        }
        self.bodies = Arc::new(bodies(scene));
        let meshes = scene.meshes.iter();
        self.found_in = meshes
            .map(|m| Found {
                id: m.id,
                key: BufferKey::of(m),
                _vertices: Arc::downgrade(&m.vertices),
                _indices: Arc::downgrade(&m.indices),
            })
            .collect();
        let keys: HashSet<BufferKey> = self.found_in.iter().map(|found| found.key).collect();
        let has = |sources: &[Source]| sources.iter().all(|(key, ..)| keys.contains(key));
        self.runs.retain(|key, _| keys.contains(key));
        self.faces.retain(|_, face| has(&face.sources));
        self.jobs.retain(|_, job| has(&job.sources));
        #[cfg(test)]
        {
            self.searches += 1;
        }
    }

    /// Whether it holds nothing of any scene.
    pub(super) fn is_empty(&self) -> bool {
        self.found_in.is_empty()
    }

    /// The bodies that a plane crosses, of those meshes that `which` picks. `slot` is the place of the
    /// plane in its clip.
    pub(super) fn tasks(
        &self,
        scene: &Scene3dData,
        slot: usize,
        plane: &Plane,
        which: &dyn Fn(usize, &CpuMesh) -> bool,
    ) -> Vec<Task> {
        let tasks = self.bodies.iter().enumerate().filter_map(|(i, body)| {
            let meshes = scene.meshes.get(body.meshes.clone())?;
            // The cut face of a sheet lies inside its own thickness.
            let is_crossed = |m: &CpuMesh| crosses(plane, &thickened(m, body.kind));
            if !meshes.iter().any(is_crossed) {
                return None;
            }
            let picked = body.cut_meshes(scene, which);
            let sources = meshes.iter().zip(picked);
            let sources = sources.map(|(m, cut)| (BufferKey::of(m), bits(&m.transform), cut));
            let task = Task {
                place: (slot, body.name),
                body: i,
                sources: sources.collect(),
            };
            task.sources.iter().any(|(.., cut)| *cut).then_some(task)
        });
        tasks.collect()
    }

    fn is_done(&self, task: &Task, plane: &Plane) -> bool {
        let kind = self.bodies.get(task.body).map(|b| b.kind);
        self.faces.get(&task.place).is_some_and(|face| {
            face.plane == *plane && Some(face.kind) == kind && face.sources == task.sources
        })
    }

    /// The less, the sooner a body is cut: what was begun is ended, then come those without a face and of
    /// them the largest, then those whose face is the oldest.
    fn rank(&self, scene: &Scene3dData, task: &Task) -> (u8, u64, Reverse<u32>) {
        let made = self.faces.get(&task.place).map(|face| face.made);
        let first = if self.jobs.contains_key(&task.place) {
            0
        } else {
            1 + u8::from(made.is_some())
        };
        let meshes = self.bodies.get(task.body);
        let meshes = meshes.and_then(|b| scene.meshes.get(b.meshes.clone()));
        let size = meshes.into_iter().flatten().map(|m| {
            let (low, high) = m.bounds;
            let sides = [0, 1, 2].map(|k| high[k] - low[k]);
            sides.iter().map(|v| v * v).sum::<f32>()
        });
        // The bits of numbers that are not below 0 are in the order of the numbers.
        let size = size.fold(0.0, f32::max).to_bits();
        (first, made.unwrap_or(0), Reverse(size))
    }

    /// Goes on with a body as far as one step gets, and tells how much of `left` it took.
    fn advance(
        &mut self,
        scene: &Scene3dData,
        task: &Task,
        plane: &Plane,
        left: usize,
    ) -> Option<usize> {
        let bodies = Arc::clone(&self.bodies);
        let body = bodies.get(task.body)?;
        let meshes = scene.meshes.get(body.meshes.clone())?;
        let started = self.jobs.remove(&task.place).filter(|job| {
            // One that has only begun to read can as well take the plane of this frame.
            job.sources == task.sources && (job.plane == *plane || job.has_cut())
        });
        let mut job = started.unwrap_or_else(|| Job {
            plane: *plane,
            sources: task.sources.clone(),
            next: 0,
            lines: Vec::new(),
            pieces: None,
            cuts: Vec::new(),
        });
        let took = if let Some(mesh) = meshes.get(job.next) {
            let is_cut = task.sources.get(job.next).is_some_and(|(.., cut)| *cut)
                && crosses(&job.plane, &thickened(mesh, body.kind));
            if is_cut {
                self.cut_mesh(&mut job, mesh, body, left)
            } else {
                job.next += 1;
                0
            }
        } else {
            let lines = &mut job.lines;
            let left = job
                .pieces
                .get_or_insert_with(|| pieces(std::mem::take(lines)));
            let Some(piece) = left.pop() else {
                self.turn += 1;
                job.cuts.sort_by_key(|(k, _)| *k);
                let face = Face {
                    plane: job.plane,
                    kind: body.kind,
                    sources: job.sources,
                    cuts: job.cuts,
                    made: self.turn,
                };
                self.faces.insert(task.place, face);
                return Some(0);
            };
            let of = piece.of;
            let before = self.faces.get(&task.place).into_iter();
            let before = before.flat_map(|face| &face.cuts);
            let before = before.filter(|(k, _)| *k == of).map(|(_, cut)| &**cut);
            let (cut, corners) = fill(piece, meshes.get(of)?, &job.plane, before, body.rank);
            job.cuts.push((of, Arc::new(cut)));
            corners * TRIANGLES_PER_CORNER
        };
        self.jobs.insert(task.place, job);
        Some(took)
    }

    /// Reads more of the next mesh of a job, or cuts it when all of it was read.
    fn cut_mesh(&mut self, job: &mut Job, mesh: &CpuMesh, body: &Body, left: usize) -> usize {
        let runs = self.runs.entry(BufferKey::of(mesh)).or_default();
        let read = if runs.is_done(mesh) {
            let boxes = mesh.indices.len() / 3 / Runs::LENGTH / BOXES_PER_TRIANGLE;
            let read = match body.kind {
                Kind::Closed => {
                    let (lines, read) = lines(mesh, runs, &job.plane);
                    if !lines.is_empty() {
                        job.lines.push((job.next, lines));
                    }
                    read
                }
                Kind::Sheet(thick) => {
                    let (cut, read) = sheet(mesh, runs, thick, &job.plane, body.rank);
                    job.cuts.extend(cut.map(|cut| (job.next, Arc::new(cut))));
                    read
                }
            };
            job.next += 1;
            boxes + read
        } else {
            runs.read(mesh, left)
        };
        #[cfg(test)]
        {
            self.read += read;
        }
        read
    }

    /// The cuts of the bodies in the plane, with the index of the mesh of each. A body that is not done
    /// has its last cut laid onto the plane, with `in_place` only where that changes no coordinate.
    pub(super) fn cuts(
        &mut self,
        scene: &Scene3dData,
        plane: &Plane,
        tasks: &[Task],
        in_place: bool,
    ) -> Vec<Placed> {
        let mut out = Vec::new();
        for task in tasks {
            let is_done = self.is_done(task, plane);
            let (Some(face), Some(body)) =
                (self.faces.get_mut(&task.place), self.bodies.get(task.body))
            else {
                continue;
            };
            let can_stay = is_done || !in_place || shares_coordinates(face, task, plane);
            for (k, cut) in &mut face.cuts {
                let i = body.meshes.start + *k;
                let (Some(mesh), true) = (scene.meshes.get(i), can_stay) else {
                    continue;
                };
                recolor(cut, mesh);
                if is_done {
                    out.push((i, Arc::clone(cut)));
                } else if task.sources.get(*k).is_some_and(|(.., is_cut)| *is_cut) {
                    let was = face.sources.get(*k).map(|(_, place, _)| *place);
                    let moved = was.and_then(|was| moved(&was, &mesh.transform));
                    let cut = moved.and_then(|by| carried(cut, &face.plane, &by, plane));
                    out.extend(cut.map(|cut| (i, Arc::new(cut))));
                }
            }
        }
        // What lies under the others comes first.
        out.sort_by_key(|(_, cut)| Reverse(cut.rank));
        out
    }
}

/// The way from where a mesh was to where it is.
fn moved(was: &[u32; 16], now: &[f32; 16]) -> Option<Transform> {
    if *was == bits(now) {
        return Some(Transform::IDENTITY);
    }
    let was = Transform::new(was.map(|v| f64::from(f32::from_bits(v)))).ok()?;
    let now = Transform::new(now.map(f64::from)).ok()?;
    Some(now.after(&was.inverse()))
}

/// Whether a place in the plane of a face has the same coordinates in `plane`, and the body is where it
/// was.
fn shares_coordinates(face: &Face, task: &Task, plane: &Plane) -> bool {
    let from = &face.plane;
    let shift = sub(plane.origin(), from.origin());
    let is_near = |v: f64| v.abs() < 1e-9;
    face.sources == task.sources
        && is_near(length(sub(from.u(), plane.u())))
        && is_near(length(sub(from.v(), plane.v())))
        && is_near(dot(shift, plane.u()))
        && is_near(dot(shift, plane.v()))
}

/// The bodies that a plane crosses in the scene of one of several cutters, by its place among them.
pub(super) type Crossed<'a> = (usize, &'a Plane, &'a [Task]);

/// Cuts what is not done, as much as one frame has time for, in the order of need among all planes and
/// scenes. Tells whether all is done.
pub(super) fn work(cutters: &mut [(&mut Cutter, &Scene3dData)], crossed: &[Crossed<'_>]) -> bool {
    let mut open: Vec<_> = (crossed.iter())
        .flat_map(|&(who, plane, tasks)| tasks.iter().map(move |task| (who, plane, task)))
        .filter(|(who, plane, task)| {
            (cutters.get(*who)).is_some_and(|(cutter, _)| !cutter.is_done(task, plane))
        })
        .collect();
    open.sort_by_cached_key(|(who, _, task)| {
        (cutters.get(*who)).map(|(cutter, scene)| cutter.rank(scene, task))
    });
    let mut left = TRIANGLES_PER_FRAME;
    for (who, plane, task) in open {
        let Some((cutter, scene)) = cutters.get_mut(who) else {
            continue;
        };
        while !cutter.is_done(task, plane) {
            if left == 0 {
                return false;
            }
            // Each step counts, so that they come to an end.
            let Some(took) = cutter.advance(scene, task, plane, left) else {
                break;
            };
            left = left.saturating_sub(took.max(1));
        }
    }
    true
}
