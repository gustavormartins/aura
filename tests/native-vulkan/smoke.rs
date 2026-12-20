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

unsafe extern "C" {
    fn smoke_cache_save(ctx: *mut c_void, path: *const std::ffi::c_char) -> c_int;
    fn smoke_cache_load(ctx: *mut c_void, path: *const std::ffi::c_char) -> c_int;
}
#[test]
fn native_pipeline_cache_roundtrip() {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let dir = std::path::PathBuf::from(std::env::var_os("SMOKE_CACHE_DIR").expect("private test cache directory"));
    let path = dir.join("pipeline.bin");
    let name = CString::new(path.as_os_str().as_bytes()).unwrap();
    let bytes = include_bytes!(env!("SMOKE_SPV"));
    let words: Vec<u32> = bytes.chunks_exact(4)
        .map(|x| u32::from_le_bytes(x.try_into().unwrap())).collect();
    {
        let ctx = Context(NonNull::new(unsafe { smoke_open() }).unwrap());
        assert_eq!(unsafe { smoke_cache_load(ctx.0.as_ptr(), name.as_ptr()) }, 0);
        let mut pipelines = PreparedPipelines::new([1u32]);
        pipelines.prepare(&1, || ctx.prepare(&words)).unwrap();
        pipelines.enter_interactive().unwrap();
        pipelines.get_for_render(&1).unwrap().dispatch();
        assert_eq!(unsafe { smoke_cache_save(ctx.0.as_ptr(), name.as_ptr()) }, 1);
    }
    {
        let ctx = Context(NonNull::new(unsafe { smoke_open() }).unwrap());
        assert_eq!(unsafe { smoke_cache_load(ctx.0.as_ptr(), name.as_ptr()) }, 1);
        let mut pipelines = PreparedPipelines::new([1u32]);
        assert_eq!(pipelines.progress(), (0, 1));
        assert_eq!(pipelines.enter_interactive(), Err(EnterError::PendingPipelines));
        pipelines.prepare(&1, || ctx.prepare(&words)).unwrap();
        pipelines.enter_interactive().unwrap();
        pipelines.get_for_render(&1).unwrap().dispatch();
    }
    let original = std::fs::read(&path).unwrap();
    assert!(original.len() >= 104);
    let ctx = Context(NonNull::new(unsafe { smoke_open() }).unwrap());
    for offset in [0, 8, 12, 16, 24, 40, 56, 72, 88] {
        let mut wrong = original.clone();
        wrong[offset] ^= 1;
        std::fs::write(&path, wrong).unwrap();
        assert_eq!(unsafe { smoke_cache_load(ctx.0.as_ptr(), name.as_ptr()) }, 0, "offset {offset}");
    }
    std::fs::write(&path, &original[..41]).unwrap();
    assert_eq!(unsafe { smoke_cache_load(ctx.0.as_ptr(), name.as_ptr()) }, 0);
    std::fs::remove_file(&path).unwrap();
    eprintln!("Vulkan cache persisted and reopened across device sessions; stale identity and truncated data rejected.");
}

#[test]
fn native_translated_empty_compute() {
    let ctx = Context(NonNull::new(unsafe { smoke_open() }).unwrap());
    let path = std::env::var_os("TRANSLATED_SPV").expect("translated SPIR-V path");
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(bytes.len() % 4, 0);
    let words: Vec<u32> = bytes.chunks_exact(4)
        .map(|x| u32::from_le_bytes(x.try_into().unwrap())).collect();
    let mut pipelines = PreparedPipelines::new([1u32]);
    pipelines.prepare(&1, || ctx.prepare(&words)).unwrap();
    pipelines.enter_interactive().unwrap();
    pipelines.get_for_render(&1).unwrap().dispatch();
    eprintln!("Canonical synthetic GFX10 end program translated to SPIR-V and dispatched.");
}

unsafe extern "C" {
    fn scalar_result_test(words: *const u32, bytes: usize, expected: u32) -> c_int;
}
#[test]
fn native_translated_scalar_compute() {
    let bytes = std::fs::read(std::env::var_os("SCALAR_SPV").expect("scalar module")).unwrap();
    assert_eq!(bytes.len() % 4, 0);
    let words: Vec<u32> = bytes.chunks_exact(4)
        .map(|x| u32::from_le_bytes(x.try_into().unwrap())).collect();
    assert_eq!(unsafe { scalar_result_test(words.as_ptr(), std::mem::size_of_val(words.as_slice()), 32) }, 1);
}

unsafe extern "C" {
    fn dynamic_result_test(words: *const u32, bytes: usize, expected: *const u32, input: u32) -> c_int;
}
#[test]
fn native_translated_vector_compute() {
    let bytes = std::fs::read(std::env::var_os("VECTOR_SPV").expect("vector module")).unwrap();
    assert_eq!(bytes.len()%4,0);
    let words:Vec<u32> = bytes.chunks_exact(4).map(|x|u32::from_le_bytes(x.try_into().unwrap())).collect();
    let base:[u32;32]=std::array::from_fn(|i| {
        let mut value = if i < 16 { 10 } else { 7 };
        let mut active = i < 16;
        for remaining in (1..=3).rev() {
            if active { value += 1; }
            if remaining == 2 {
                active = i % 2 == 0;
                if active { value += 4; }
            }
        }
        value + 2
    });
    for input in [0u32,1,2,3,7,16,31,64,65,u32::MAX] {
        let mut expected=[0u32;33];
        expected[32]=input;
        for lane in 0..32 {
            let mut value=base[lane]+5;
            for outer in 1..=input.min(64) {
                value += (outer + u32::from(lane%2==0))/2;
                if outer%2==1 && lane%2==0 { value+=3; }
            }
            expected[lane]=value;
        }
        assert_eq!(unsafe { dynamic_result_test(words.as_ptr(),std::mem::size_of_val(words.as_slice()),expected.as_ptr(),input) },1);
        eprintln!("Nested loops, crossing branches, EXEC and 32 lanes verified for input {input}");
    }
}

unsafe extern "C" {
    fn memory_result_test(words:*const u32,bytes:usize)->c_int;
}
#[test]
fn native_translated_memory_compute(){
    let bytes=std::fs::read(std::env::var_os("MEMORY_SPV").expect("memory module")).unwrap();
    assert_eq!(bytes.len()%4,0);
    let words:Vec<u32>=bytes.chunks_exact(4).map(|x|u32::from_le_bytes(x.try_into().unwrap())).collect();
    assert_eq!(unsafe{memory_result_test(words.as_ptr(),std::mem::size_of_val(words.as_slice()))},1);
    eprintln!("GFX10 dword load/store synthetic ABI: input 37 unchanged, output 42 verified.");
}
