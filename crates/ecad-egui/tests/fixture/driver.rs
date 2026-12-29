//! A driver of OpenGL that draws nothing and counts what it is asked for.
#![expect(
    unsafe_code,
    reason = "the calls of OpenGL are counted by functions that stand in for a driver"
)]

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;

use egui_glow::glow;

thread_local! {
    pub static CALLS: Cell<usize> = const { Cell::new(0) };
    pub static DRAWS: Cell<usize> = const { Cell::new(0) };
    /// Bytes given to buffers, and the buffers that were made and not deleted.
    #[allow(dead_code, reason = "only the tests of uploads read it")]
    pub static BYTES: Cell<isize> = const { Cell::new(0) };
    #[allow(dead_code, reason = "as above")]
    pub static BUFFERS: Cell<i32> = const { Cell::new(0) };
    static NAMES: Cell<u32> = const { Cell::new(1) };
}

fn next_name() -> u32 {
    NAMES.set(NAMES.get() + 1);
    NAMES.get()
}

extern "C" fn any() -> usize {
    CALLS.set(CALLS.get() + 1);
    1
}

extern "C" fn no_error() -> u32 {
    glow::NO_ERROR
}

extern "C" fn draw() {
    any();
    DRAWS.set(DRAWS.get() + 1);
}

extern "C" fn create() -> u32 {
    next_name()
}

extern "C" fn generate(count: i32, out: *mut u32) {
    for i in 0..count as usize {
        // SAFETY: the caller gives room for `count` names, as OpenGL asks for.
        unsafe { *out.add(i) = next_name() };
    }
}

extern "C" fn generate_buffers(count: i32, out: *mut u32) {
    BUFFERS.set(BUFFERS.get() + count);
    generate(count, out);
}

extern "C" fn delete_buffers(count: i32, _: *const u32) {
    any();
    BUFFERS.set(BUFFERS.get() - count);
}

extern "C" fn fill_buffer(_: u32, size: isize, _: *const c_void, _: u32) {
    any();
    BYTES.set(BYTES.get() + size);
}

extern "C" fn text(name: u32) -> *const c_char {
    let text: &CStr = if name == glow::SHADING_LANGUAGE_VERSION {
        c"3.30"
    } else {
        c"3.3 counting"
    };
    text.as_ptr()
}

extern "C" fn integer(name: u32, out: *mut i32) {
    let value = if name == glow::MAX_TEXTURE_SIZE {
        8192
    } else {
        0
    };
    // SAFETY: the caller gives room for the number, as OpenGL asks for.
    unsafe { *out = value };
}

extern "C" fn status(_: u32, name: u32, out: *mut i32) {
    // SAFETY: the caller gives room for the number, as OpenGL asks for.
    unsafe { *out = i32::from(name != glow::INFO_LOG_LENGTH) };
}

/// OpenGL without a machine that draws: every call succeeds.
pub fn driver() -> Arc<glow::Context> {
    let load = |name: &str| -> *const c_void {
        match name {
            "glGetString" | "glGetStringi" => text as *const c_void,
            "glGetIntegerv" => integer as *const c_void,
            "glGetShaderiv" | "glGetProgramiv" => status as *const c_void,
            "glCreateShader" | "glCreateProgram" => create as *const c_void,
            "glGenBuffers" => generate_buffers as *const c_void,
            "glDeleteBuffers" => delete_buffers as *const c_void,
            "glBufferData" => fill_buffer as *const c_void,
            "glGetError" => no_error as *const c_void,
            _ if name.starts_with("glGen") && !name.contains("Mipmap") => generate as *const c_void,
            _ if name.starts_with("glDraw") && !name.starts_with("glDrawBuffer") => {
                draw as *const c_void
            }
            _ => any as *const c_void,
        }
    };
    // SAFETY: the functions above have the shape of those that glow asks for by these names. The others
    // are called with whatever arguments, which `any` does not look at.
    Arc::new(unsafe { glow::Context::from_loader_function(load) })
}
