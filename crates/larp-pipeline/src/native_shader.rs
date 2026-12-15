//! Experimental native shader preparation boundary.
//! SPDX-License-Identifier: GPL-3.0-or-later
use anyhow::{Context, Result};
use larp_core::loading_gate::PrepareError;
use larp_core::prepared_pipelines::PreparedPipelines;
use crate::{Cache, CacheKey, Converter};

/// Versioned offline converter for the synthetic scalar ABI only.
/// Bump version on any semantic or output change.
pub struct SyntheticScalarSpirv;
impl Converter for SyntheticScalarSpirv {
    fn id(&self) -> &'static str { "native.spirv.synthetic-scalar" }
    fn version(&self) -> u32 { 1 }
    fn convert(&self, input: &[u8]) -> Result<Vec<u8>> {
        let words = larp_shader::spirv::translate_scalar_compute(input)?;
        Ok(words.iter().flat_map(|w| w.to_le_bytes()).collect())
    }
}
pub fn shader_key(code: &[u8]) -> String {
    CacheKey::new(&SyntheticScalarSpirv, code).to_hex()
}
/// The caller's key must include all shader and pipeline state and device
/// identity. Cache bytes are trusted local data; the backend must fully
/// validate SPIR-V and return a usable handle, not queued work.
pub fn prepare_scalar_pipeline<K: Ord + Clone, P>(
    cache: &Cache,
    registry: &mut PreparedPipelines<K, P>,
    key: &K,
    code: &[u8],
    create: impl FnOnce(&[u32]) -> Result<P>,
) -> Result<(), PrepareError<anyhow::Error>> {
    registry.prepare(key, || {
        let path = cache.get_or_convert(&SyntheticScalarSpirv, code)?;
        use std::io::Read;
        let file = std::fs::File::open(path)?;
        let mut bytes = Vec::new();
        file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() <= 1024 * 1024, "SPIR-V cache entry too large");
        let words = larp_core::spirv_input::decode(&bytes)
            .map_err(|e| anyhow::anyhow!("invalid cached SPIR-V header: {e:?}"))
            .context("native scalar pipeline preparation")?;
        create(&words)
    })
}
