//! Synchronous native backend for a fixed, synthetic compute + graphics manifest.
//! All handles are confined to one context and to the thread owning it.
use anyhow::{Context as _, Result, ensure};
use larp_core::prepared_pipelines::PreparedPipelines;
use std::{
    ffi::{CString, c_char, c_void},
    path::Path,
    ptr::NonNull,
    time::Instant,
};

unsafe extern "C" {
    fn smoke_open() -> *mut c_void;
    fn smoke_close(ctx: *mut c_void);
    fn smoke_workload(ctx: *mut c_void, key: *const u8);
    fn smoke_report_memory(ctx: *mut c_void);
    fn smoke_pipeline_calls(ctx: *mut c_void) -> u32;
    fn smoke_cache_load(ctx: *mut c_void, path: *const c_char) -> i32;
    fn smoke_cache_save(ctx: *mut c_void, path: *const c_char) -> i32;
    fn smoke_prepare(ctx: *mut c_void, words: *const u32, bytes: usize) -> *mut c_void;
    fn smoke_destroy(ctx: *mut c_void, pipeline: *mut c_void);
    fn smoke_dispatch(ctx: *mut c_void, pipeline: *mut c_void) -> i32;
    fn graphics_prepare_generated(
        ctx: *mut c_void,
        v: *const u32,
        vb: usize,
        f: *const u32,
        fb: usize,
    ) -> *mut c_void;
    fn graphics_destroy(ctx: *mut c_void, pipeline: *mut c_void);
    fn graphics_draw(ctx: *mut c_void, pipeline: *mut c_void) -> i32;
}

struct Device(NonNull<c_void>);
impl Drop for Device {
    fn drop(&mut self) {
        unsafe { smoke_close(self.0.as_ptr()) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Compute,
    Graphics,
}

struct Pipeline<'a> {
    device: &'a Device,
    handle: NonNull<c_void>,
    stage: Stage,
}
impl Drop for Pipeline<'_> {
    fn drop(&mut self) {
        let destroy = match self.stage {
            Stage::Compute => smoke_destroy,
            Stage::Graphics => graphics_destroy,
        };
        unsafe { destroy(self.device.0.as_ptr(), self.handle.as_ptr()) }
    }
}

const VERT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/offscreen.vert.spv"));
const FRAG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sampled.frag.spv"));

fn workload(code: &[u8], compute: &[u32]) -> blake3::Hash {
    let mut h = blake3::Hasher::new();
    // The C source includes the layout, sampler, attachment and render state.
    for part in [
        b"native-probe-v1".as_slice(),
        include_bytes!("../../larp-shader/src/spirv.rs"),
        include_bytes!("vulkan.c"),
        code,
        VERT,
        FRAG,
    ] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    for word in compute {
        h.update(&word.to_le_bytes());
    }
    h.finalize()
}

pub fn probe(code: &[u8], cache: &Path) -> Result<()> {
    let device =
        Device(NonNull::new(unsafe { smoke_open() }).context("Vulkan device unavailable")?);
    let ctx = device.0.as_ptr();
    let start = Instant::now();
    let words = larp_shader::spirv::translate_empty_compute(code)?;
    println!("gfx10_translation_ns={}", start.elapsed().as_nanos());
    let key = workload(code, &words);
    larp_core::ensure_outside_repo(cache)?;
    std::fs::create_dir_all(cache)?;
    let path = cache.join(format!("{}.vkcache", key.to_hex()));
    let path = CString::new(path.as_os_str().as_encoded_bytes())?;
    unsafe { smoke_workload(ctx, key.as_bytes().as_ptr()) };
    let loaded = unsafe { smoke_cache_load(ctx, path.as_ptr()) } == 1;
    let stages = [Stage::Compute, Stage::Graphics];
    let mut pipelines = PreparedPipelines::new(stages);
    for stage in stages {
        let start = Instant::now();
        pipelines
            .prepare(&stage, || -> Result<_> {
                let handle = match stage {
                    Stage::Compute => unsafe {
                        smoke_prepare(ctx, words.as_ptr(), words.len() * 4)
                    },
                    Stage::Graphics => {
                        let decode = |data| {
                            larp_core::spirv_input::decode(data)
                                .map_err(|e| anyhow::anyhow!("SPIR-V: {e:?}"))
                        };
                        let v = decode(VERT)?;
                        let f = decode(FRAG)?;
                        unsafe {
                            graphics_prepare_generated(
                                ctx,
                                v.as_ptr(),
                                v.len() * 4,
                                f.as_ptr(),
                                f.len() * 4,
                            )
                        }
                    }
                };
                Ok(Pipeline {
                    device: &device,
                    handle: NonNull::new(handle).context("pipeline creation failed")?,
                    stage,
                })
            })
            .map_err(|e| anyhow::anyhow!("prepare: {e:?}"))?;
        let label = if stage == Stage::Compute {
            "compute"
        } else {
            "graphics"
        };
        println!(
            "cache_loaded={loaded} {label}_prepare_us={}",
            start.elapsed().as_micros()
        );
    }
    ensure!(
        unsafe { smoke_cache_save(ctx, path.as_ptr()) } == 1,
        "cache write failed"
    );
    unsafe { smoke_report_memory(ctx) };
    let before = unsafe { smoke_pipeline_calls(ctx) };
    ensure!(
        before == 2,
        "expected two driver pipeline calls during loading"
    );
    pipelines
        .enter_interactive()
        .map_err(|e| anyhow::anyhow!("gate: {e:?}"))?;
    const N: usize = 120;
    let mut frames = [0u128; N];
    let mut compute = [0u128; N];
    for (index, time) in frames.iter_mut().enumerate() {
        let start = Instant::now();
        for stage in stages {
            let pipeline = pipelines
                .get_for_render(&stage)
                .map_err(|e| anyhow::anyhow!("render suspended: {e:?}"))?;
            let submit = match stage {
                Stage::Compute => smoke_dispatch,
                Stage::Graphics => graphics_draw,
            };
            ensure!(
                unsafe { submit(ctx, pipeline.handle.as_ptr()) } == 1,
                "Vulkan submit or readback failed"
            );
            if stage == Stage::Compute {
                compute[index] = start.elapsed().as_nanos();
            }
        }
        *time = start.elapsed().as_nanos();
    }
    ensure!(
        before == unsafe { smoke_pipeline_calls(ctx) },
        "interactive pipeline creation"
    );
    // Record only after the loop, keeping I/O outside the measured interval.
    unsafe { smoke_report_memory(ctx) };
    if std::env::var_os("SMOKE_TRACE_FRAMES").is_some() {
        for (index, (&total, &first)) in frames.iter().zip(&compute).enumerate() {
            println!("frame_ns {index} {first} {} {total}", total - first);
        }
    }
    frames.sort_unstable();
    println!(
        "synthetic_offscreen frames=120 loading_creates={before} interactive_creates=0 p50_ns={} p95_ns={} p99_ns={} max_ns={}",
        frames[59], frames[113], frames[118], frames[119]
    );
    Ok(())
}

mod scalar;
pub use scalar::compute_probe;
