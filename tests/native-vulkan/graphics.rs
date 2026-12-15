// SPDX-License-Identifier: GPL-3.0-or-later
#[path = "../../crates/larp-core/src/loading_gate.rs"]
mod loading_gate;
#[path = "../../crates/larp-core/src/prepared_pipelines.rs"]
mod prepared_pipelines;
#[path = "../../crates/larp-core/src/spirv_input.rs"]
mod spirv_input;
use std::{ffi::{c_int, c_void}, ptr::NonNull};
use loading_gate::{EnterError, PrepareError};
use prepared_pipelines::PreparedPipelines;
unsafe extern "C" {
    fn smoke_open() -> *mut c_void;
    fn smoke_close(c: *mut c_void);
    fn graphics_prepare(c: *mut c_void, v: *const u32, vb: usize, f: *const u32, fb: usize) -> *mut c_void;
    fn graphics_destroy(c: *mut c_void, g: *mut c_void);
    fn graphics_draw(c: *mut c_void, g: *mut c_void) -> c_int;
}
struct Context(NonNull<c_void>);
impl Drop for Context {
    fn drop(&mut self) { unsafe { smoke_close(self.0.as_ptr()) } }
}
struct Graphics<'a>(&'a Context, NonNull<c_void>);
impl Drop for Graphics<'_> {
    fn drop(&mut self) { unsafe { graphics_destroy(self.0.0.as_ptr(), self.1.as_ptr()) } }
}
#[test]
fn native_offscreen_graphics() {
    let ctx = Context(NonNull::new(unsafe { smoke_open() }).expect("Vulkan initialization"));
    let vert = spirv_input::decode(include_bytes!(env!("VERT_SPV"))).unwrap();
    let frag = spirv_input::decode(include_bytes!(env!("FRAG_SPV"))).unwrap();
    let mut registry = PreparedPipelines::new([1u32]);
    let mut creates = 0;
    assert_eq!(registry.enter_interactive(), Err(EnterError::PendingPipelines));
    registry.prepare(&1, || {
        creates += 1;
        let g = unsafe { graphics_prepare(ctx.0.as_ptr(), vert.as_ptr(), std::mem::size_of_val(vert.as_slice()),
                                          frag.as_ptr(), std::mem::size_of_val(frag.as_slice())) };
        NonNull::new(g).map(|p| Graphics(&ctx, p)).ok_or("graphics preparation failed")
    }).unwrap();
    registry.enter_interactive().unwrap();
    for _ in 0..16 {
        let g = registry.get_for_render(&1).unwrap();
        assert_eq!(unsafe { graphics_draw(g.0.0.as_ptr(), g.1.as_ptr()) }, 1);
    }
    assert_eq!(registry.prepare::<()>(&1, || panic!("interactive creation")), Err(PrepareError::NotLoading));
    assert_eq!(creates, 1);
    eprintln!("16 offscreen frames, 4096 verified RGBA pixels, 1 graphics pipeline created before interactive mode.");
}

unsafe extern "C" {
    fn texture_budget_test() -> c_int;
}
#[test]
fn native_texture_budget() {
    assert_eq!(unsafe { texture_budget_test() }, 1);
}

unsafe extern "C" {
    fn graphics_prepare_sampled(c: *mut c_void, v: *const u32, vb: usize, f: *const u32, fb: usize) -> *mut c_void;
}
#[test]
fn native_sampled_mip_chain() {
    let ctx = Context(NonNull::new(unsafe { smoke_open() }).expect("Vulkan initialization"));
    let vert = spirv_input::decode(include_bytes!(env!("VERT_SPV"))).unwrap();
    let frag = spirv_input::decode(include_bytes!(env!("SAMPLED_SPV"))).unwrap();
    let mut registry = PreparedPipelines::new([1u32]);
    registry.prepare(&1, || {
        let g = unsafe { graphics_prepare_sampled(ctx.0.as_ptr(), vert.as_ptr(), std::mem::size_of_val(vert.as_slice()),
            frag.as_ptr(), std::mem::size_of_val(frag.as_slice())) };
        NonNull::new(g).map(|p| Graphics(&ctx, p)).ok_or("sampled graphics preparation failed")
    }).unwrap();
    registry.enter_interactive().unwrap();
    for _ in 0..16 {
        let g = registry.get_for_render(&1).unwrap();
        assert_eq!(unsafe { graphics_draw(g.0.0.as_ptr(), g.1.as_ptr()) }, 1);
    }
    assert_eq!(registry.prepare::<()>(&1, || panic!("interactive creation")), Err(PrepareError::NotLoading));
    eprintln!("Three uploaded mip levels sampled, 4096 RGBA pixels verified across 16 frames.");
}

unsafe extern "C" {
    fn graphics_prepare_generated(c: *mut c_void, v: *const u32, vb: usize, f: *const u32, fb: usize) -> *mut c_void;
}
#[test]
fn native_generated_mip_chain() {
    let ctx = Context(NonNull::new(unsafe { smoke_open() }).expect("Vulkan initialization"));
    let vert = spirv_input::decode(include_bytes!(env!("VERT_SPV"))).unwrap();
    let frag = spirv_input::decode(include_bytes!(env!("SAMPLED_SPV"))).unwrap();
    let mut registry = PreparedPipelines::new([1u32]);
    registry.prepare(&1, || {
        let g = unsafe { graphics_prepare_generated(ctx.0.as_ptr(), vert.as_ptr(), std::mem::size_of_val(vert.as_slice()),
            frag.as_ptr(), std::mem::size_of_val(frag.as_slice())) };
        NonNull::new(g).map(|p| Graphics(&ctx, p)).ok_or("generated mip preparation failed")
    }).unwrap();
    registry.enter_interactive().unwrap();
    for _ in 0..16 {
        let g = registry.get_for_render(&1).unwrap();
        assert_eq!(unsafe { graphics_draw(g.0.0.as_ptr(), g.1.as_ptr()) }, 1);
    }
    eprintln!("Two GPU-command-generated mip levels, three sampled LODs, 4096 pixels checked with UNORM rounding tolerance.");
}
