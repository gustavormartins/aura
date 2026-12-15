// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone native Vulkan smoke test, using the actual shared Rust gate.
#[path = "../../crates/larp-core/src/loading_gate.rs"]
mod loading_gate;
#[path = "../../crates/larp-core/src/prepared_pipelines.rs"]
mod prepared_pipelines;

use std::ffi::{c_int, c_void};
use std::ptr::NonNull;
use loading_gate::{EnterError, Phase, PrepareError, RenderError};
use prepared_pipelines::PreparedPipelines;

unsafe extern "C" {
    fn smoke_open() -> *mut c_void;
    fn smoke_close(ctx: *mut c_void);
    fn smoke_prepare(ctx: *mut c_void, words: *const u32, bytes: usize) -> *mut c_void;
    fn smoke_destroy(ctx: *mut c_void, pipeline: *mut c_void);
    fn smoke_dispatch(ctx: *mut c_void, pipeline: *const c_void) -> c_int;
}
struct Context(NonNull<c_void>);
impl Drop for Context {
    fn drop(&mut self) { unsafe { smoke_close(self.0.as_ptr()) } }
}
struct Pipeline<'a> {
    ctx: &'a Context,
    handle: NonNull<c_void>,
}
impl Drop for Pipeline<'_> {
    fn drop(&mut self) { unsafe { smoke_destroy(self.ctx.0.as_ptr(), self.handle.as_ptr()) } }
}
impl Context {
    fn prepare(&self, words: &[u32]) -> Result<Pipeline<'_>, &'static str> {
        let raw = unsafe { smoke_prepare(self.0.as_ptr(), words.as_ptr(), std::mem::size_of_val(words)) };
        Ok(Pipeline { ctx: self, handle: NonNull::new(raw).ok_or("Vulkan pipeline creation failed")? })
    }
}
impl Pipeline<'_> {
    fn dispatch(&self) {
        assert_eq!(unsafe { smoke_dispatch(self.ctx.0.as_ptr(), self.handle.as_ptr()) }, 1);
    }
}

#[test]
fn native_vulkan_pipeline_gate() {
    let ctx = Context(NonNull::new(unsafe { smoke_open() }).expect("Vulkan initialization failed"));
    let bytes = include_bytes!(env!("SMOKE_SPV"));
    assert_eq!(bytes.len() % 4, 0);
    let words: Vec<u32> = bytes.chunks_exact(4)
        .map(|x| u32::from_le_bytes(x.try_into().unwrap())).collect();
    assert_eq!(words[0], 0x0723_0203);
    let mut pipelines = PreparedPipelines::new([1u32]);
    let mut creates = 0;
    assert_eq!(pipelines.enter_interactive(), Err(EnterError::PendingPipelines));
    pipelines.prepare(&1, || { creates += 1; ctx.prepare(&words) }).unwrap();
    pipelines.enter_interactive().unwrap();
    for _ in 0..1000 { assert!(pipelines.get_for_render(&1).is_ok()); }
    pipelines.get_for_render(&1).unwrap().dispatch();
    assert_eq!(pipelines.prepare::<()>(&1, || panic!("interactive creation")), Err(PrepareError::NotLoading));
    assert_eq!(creates, 1);
    assert!(matches!(pipelines.get_for_render(&2), Err(RenderError::MissingPipeline)));
    assert_eq!(pipelines.phase(), Phase::Loading);
    assert_eq!(pipelines.enter_interactive(), Err(EnterError::PendingPipelines));
    assert!(matches!(pipelines.get_for_render(&1), Err(RenderError::NotInteractive)));
    pipelines.prepare(&2, || { creates += 1; ctx.prepare(&words) }).unwrap();
    pipelines.enter_interactive().unwrap();
    pipelines.get_for_render(&1).unwrap().dispatch();
    pipelines.get_for_render(&2).unwrap().dispatch();
    assert_eq!(creates, 2);
    eprintln!("Two Vulkan pipeline creations during loading; 1000 lookups and three successful dispatches.");
}
