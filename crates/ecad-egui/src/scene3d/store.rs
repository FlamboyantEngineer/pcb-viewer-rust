//! The buffers of meshes on the GPU, which all views of one context share, and what is left to be freed
//! when a view is gone.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use egui_glow::glow::{self, HasContext as _};

use super::CpuMesh;
use super::draw::BufferKey;
use crate::glsl::{ContextId, filled};

/// A GL object of a dropped view, freed by the next paint on its context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Orphan {
    /// A buffer.
    Buffer(glow::Buffer),
    /// A vertex array. Its buffers are listed apart.
    Array(glow::VertexArray),
    /// A texture.
    Texture(glow::Texture),
    /// A shader program.
    Program(glow::Program),
}

/// GL objects that nothing uses, with the context they belong to. glow handles are plain ids, so a view
/// cannot free them when it drops (it has no context then); the next 3D paint, or 2D GPU paint, on that
/// context does.
static ORPHANS: Mutex<Vec<(ContextId, Orphan)>> = Mutex::new(Vec::new());

/// Removes and returns the orphans of `context`, and forgets those whose context is gone:
/// they went with it.
pub(super) fn take_orphans(context: &ContextId) -> Vec<Orphan> {
    let Ok(mut all) = ORPHANS.lock() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    all.retain(|(c, o)| {
        let here = c == context;
        if here {
            out.push(*o);
        }
        !here && c.is_alive()
    });
    out
}

/// Leaves objects of `context` to its next paint.
pub(crate) fn abandon(context: &ContextId, objects: impl IntoIterator<Item = Orphan>) {
    if let Ok(mut all) = ORPHANS.lock() {
        all.extend(objects.into_iter().map(|o| (context.clone(), o)));
    }
}

/// Frees the objects of `gl` that nothing uses any more.
pub(crate) fn free_orphans(gl: &Arc<glow::Context>) {
    for o in take_orphans(&ContextId::of(gl)) {
        unsafe {
            match o {
                Orphan::Buffer(buffer) => gl.delete_buffer(buffer),
                Orphan::Array(array) => gl.delete_vertex_array(array),
                Orphan::Texture(texture) => gl.delete_texture(texture),
                Orphan::Program(p) => gl.delete_program(p),
            }
        }
    }
}

/// The vertices and triangles of a mesh on the GPU. The last view that lets go of them leaves them to
/// the next paint on their context.
pub(super) struct Resident {
    context: ContextId,
    // Held so the allocation, and with it the key's addresses, stays unique while the
    // GL objects exist.
    _vertices: Weak<[f32]>,
    _indices: Weak<[u32]>,
    pub vao: glow::VertexArray,
    vbo: glow::Buffer,
    pub ebo: glow::Buffer,
    pub count: i32,
    /// Bytes of both buffers.
    size: usize,
    /// The index buffer of the triangles' edges and its length, made when first drawn. `None` when the
    /// driver has no room for it.
    lines: OnceLock<Option<(glow::Buffer, i32)>>,
}

impl Drop for Resident {
    fn drop(&mut self) {
        let buffers = [self.vbo, self.ebo].into_iter();
        let buffers = buffers.chain(self.lines().map(|(buffer, _)| buffer));
        let array = std::iter::once(Orphan::Array(self.vao));
        abandon(&self.context, array.chain(buffers.map(Orphan::Buffer)));
    }
}

/// Bytes of the vertices and triangles of a mesh.
pub(super) fn bytes_of(mesh: &CpuMesh) -> usize {
    size_of_val(&*mesh.vertices) + size_of_val(&*mesh.indices)
}

/// The meshes that some view has on the GPU, for each context.
type Shelf = (ContextId, HashMap<BufferKey, Weak<Resident>>);

static SHELVES: Mutex<Vec<Shelf>> = Mutex::new(Vec::new());

impl Resident {
    /// What another view of this context has uploaded.
    pub fn find(context: &ContextId, key: BufferKey) -> Option<Arc<Self>> {
        let shelves = SHELVES.lock().ok()?;
        let (_, shelf) = shelves.iter().find(|(c, _)| c == context)?;
        shelf.get(&key)?.upgrade()
    }

    /// Uploads a mesh, for every view of this context. `None` when the driver refuses it.
    pub fn new(gl: &glow::Context, context: &ContextId, mesh: &CpuMesh) -> Option<Arc<Self>> {
        let made = unsafe {
            let vao = gl.create_vertex_array().ok()?;
            gl.bind_vertex_array(Some(vao));
            let vertices = bytemuck::cast_slice(&mesh.vertices);
            let Some(vbo) = filled(gl, glow::ARRAY_BUFFER, vertices) else {
                gl.delete_vertex_array(vao);
                return None;
            };
            let triangles = bytemuck::cast_slice(&mesh.indices);
            let Some(ebo) = filled(gl, glow::ELEMENT_ARRAY_BUFFER, triangles) else {
                gl.delete_vertex_array(vao);
                gl.delete_buffer(vbo);
                return None;
            };
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);
            gl.bind_vertex_array(None);
            Arc::new(Self {
                context: context.clone(),
                _vertices: Arc::downgrade(&mesh.vertices),
                _indices: Arc::downgrade(&mesh.indices),
                vao,
                vbo,
                ebo,
                count: mesh.indices.len() as i32,
                size: bytes_of(mesh),
                lines: OnceLock::new(),
            })
        };
        made.shelve(BufferKey::of(mesh));
        Some(made)
    }

    /// Offers it to the other views of its context, and forgets what is gone.
    fn shelve(self: &Arc<Self>, key: BufferKey) {
        let Ok(mut shelves) = SHELVES.lock() else {
            return;
        };
        let place = shelves.iter().position(|(c, _)| *c == self.context);
        let place = place.unwrap_or_else(|| {
            shelves.retain(|(c, _)| c.is_alive());
            shelves.push((self.context.clone(), HashMap::new()));
            shelves.len() - 1
        });
        if let Some((_, shelf)) = shelves.get_mut(place) {
            // Only when it would grow, so that many uploads in one frame do not each go through all.
            if shelf.len() == shelf.capacity() {
                shelf.retain(|_, mesh| mesh.strong_count() > 0);
            }
            shelf.insert(key, Arc::downgrade(self));
        }
    }

    /// Bytes on the GPU.
    pub fn size(&self) -> usize {
        self.size + self.lines().map_or(0, |(_, n)| n as usize * 4)
    }

    /// The buffer with the edges of its triangles and how many indices it has, once they are made.
    pub fn lines(&self) -> Option<(glow::Buffer, i32)> {
        self.lines.get().copied().flatten()
    }

    /// Makes the edges of the triangles of `mesh`, whose buffers these are, unless that was tried before.
    /// No vertex array may be bound.
    pub fn make_lines(&self, gl: &glow::Context, mesh: &CpuMesh) {
        self.lines.get_or_init(|| {
            let edges = if super::look::is_laminate(mesh) {
                super::wire::outline(&mesh.vertices, &mesh.indices)
            } else {
                super::wire::edges(&mesh.indices)
            };
            let bytes = bytemuck::cast_slice(&edges);
            let buffer = filled(gl, glow::ELEMENT_ARRAY_BUFFER, bytes)?;
            Some((buffer, edges.len() as i32))
        });
    }
}

/// No GL here, so the handles are made up: what is checked is which of them are left to be freed.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) mod tests {
    use std::num::NonZeroU32;

    use super::*;

    pub fn id(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }

    /// Four made-up objects with numbers from `n` on.
    pub fn pretend(context: &ContextId, mesh: &CpuMesh, n: u32) -> Arc<Resident> {
        let made = Arc::new(Resident {
            context: context.clone(),
            _vertices: Arc::downgrade(&mesh.vertices),
            _indices: Arc::downgrade(&mesh.indices),
            vao: glow::NativeVertexArray(id(n)),
            vbo: glow::NativeBuffer(id(n + 1)),
            ebo: glow::NativeBuffer(id(n + 2)),
            count: 3,
            size: bytes_of(mesh),
            lines: OnceLock::from(Some((glow::NativeBuffer(id(n + 3)), 6))),
        });
        made.shelve(BufferKey::of(mesh));
        made
    }

    /// PV-V3D-1.5
    #[test]
    fn a_mesh_is_freed_when_the_last_view_lets_go_of_it() {
        let (here, other) = (Arc::new(1_u8), Arc::new(2_u8));
        let (context, other) = (ContextId::of(&here), ContextId::of(&other));
        let mesh = super::super::data::tests::mesh(None, 0.0);
        let key = BufferKey::of(&mesh);
        let first = pretend(&context, &mesh, 1);
        assert!(Resident::find(&other, key).is_none(), "another context");
        let second = Resident::find(&context, key).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        drop(first);
        assert_eq!(take_orphans(&context), []);
        drop(second);
        assert_eq!(take_orphans(&other), []);
        let buffer = |n| Orphan::Buffer(glow::NativeBuffer(id(n)));
        let array = Orphan::Array(glow::NativeVertexArray(id(1)));
        assert_eq!(
            take_orphans(&context),
            [array, buffer(2), buffer(3), buffer(4)]
        );
        assert!(take_orphans(&context).is_empty(), "the list is empty then");
        assert!(Resident::find(&context, key).is_none());
    }
}
