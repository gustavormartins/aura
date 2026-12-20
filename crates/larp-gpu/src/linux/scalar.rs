//! Native Vulkan compute backend. No Direct3D or DXC dependency.
use anyhow::{Result, ensure};
use larp_shader::spirv::{scalar_fixture, translate_scalar_compute};

unsafe extern "C" {
    fn scalar_result_test(words: *const u32, bytes: usize, expected: u32) -> i32;
}

/// Translate and run the repository's self-contained scalar GFX10 workload.
pub fn compute_probe() -> Result<u32> {
    let words = translate_scalar_compute(&scalar_fixture())?;
    // SAFETY: the C helper consumes an aligned, live slice synchronously.
    let ok =
        unsafe { scalar_result_test(words.as_ptr(), std::mem::size_of_val(words.as_slice()), 32) };
    ensure!(ok == 1, "Vulkan compute or readback failed");
    Ok(32)
}
