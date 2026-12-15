//! Prepared pipeline ownership for a platform-independent renderer.
//! GPL-3.0-or-later.
//!
//! This registry applies LoadingGate to actual backend-returned handles, rather
//! than storing a readiness flag alone. The backend must return only a usable,
//! fully prepared handle and must not compile outside the preparation callback.
//! No Vulkan objects or persistent cache format are implemented here.

use std::collections::BTreeMap;

use crate::loading_gate::{EnterError, LoadingGate, Phase, PrepareError, RenderError};

#[derive(Debug)]
pub struct PreparedPipelines<K, P> {
    gate: LoadingGate<K>,
    handles: BTreeMap<K, P>,
}

impl<K: Ord + Clone, P> PreparedPipelines<K, P> {
    pub fn new(required: impl IntoIterator<Item = K>) -> Self {
        Self {
            gate: LoadingGate::new(required),
            handles: BTreeMap::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.gate.phase()
    }

    pub fn progress(&self) -> (usize, usize) {
        self.gate.progress()
    }

    /// Create or restore a complete pipeline during loading only.
    /// A previously prepared key does not invoke the backend again.
    pub fn prepare<E>(
        &mut self,
        key: &K,
        create: impl FnOnce() -> Result<P, E>,
    ) -> Result<(), PrepareError<E>> {
        let handles = &mut self.handles;
        self.gate.prepare(key, || {
            let pipeline = create()?;
            handles.insert(key.clone(), pipeline);
            Ok(())
        })
    }

    pub fn enter_interactive(&mut self) -> Result<(), EnterError> {
        self.gate.enter_interactive()
    }

    /// Look up an existing handle without accepting a compiler callback.
    /// A missing key changes phase to Loading; the caller must suspend frames.
    pub fn get_for_render(&mut self, key: &K) -> Result<&P, RenderError> {
        self.gate.request(key.clone())?;
        // The private map is populated before the gate records readiness.
        Ok(self.handles.get(key).expect("ready pipeline must own a handle"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    struct SyntheticPipeline(u32);

    #[test]
    fn loading_requires_actual_handles() {
        let mut registry = PreparedPipelines::new([1, 2]);
        registry.prepare(&1, || Ok::<_, ()>(SyntheticPipeline(10))).unwrap();
        assert_eq!(registry.progress(), (1, 2));
        assert_eq!(registry.enter_interactive(), Err(EnterError::PendingPipelines));
        assert_eq!(registry.get_for_render(&1), Err(RenderError::NotInteractive));
        registry.prepare(&2, || Ok::<_, ()>(SyntheticPipeline(20))).unwrap();
        registry.enter_interactive().unwrap();
        assert_eq!(registry.get_for_render(&1), Ok(&SyntheticPipeline(10)));
        assert_eq!(registry.get_for_render(&2), Ok(&SyntheticPipeline(20)));
    }

    #[test]
    fn interactive_frames_reuse_handles_without_compiling() {
        let mut registry = PreparedPipelines::new([1]);
        let mut builds = 0;
        registry.prepare(&1, || {
            builds += 1;
            Ok::<_, ()>(SyntheticPipeline(10))
        }).unwrap();
        registry.prepare::<()>(&1, || panic!("duplicate build")).unwrap();
        registry.enter_interactive().unwrap();
        for _ in 0..1000 {
            assert_eq!(registry.get_for_render(&1), Ok(&SyntheticPipeline(10)));
        }
        assert_eq!(registry.prepare::<()>(&1, || panic!("interactive build")), Err(PrepareError::NotLoading));
        assert_eq!(builds, 1);
    }

    #[test]
    fn miss_suspends_rendering_until_new_handle_is_ready() {
        let mut registry = PreparedPipelines::new([1]);
        registry.prepare(&1, || Ok::<_, ()>(SyntheticPipeline(10))).unwrap();
        registry.enter_interactive().unwrap();
        assert_eq!(registry.get_for_render(&2), Err(RenderError::MissingPipeline));
        assert_eq!(registry.phase(), Phase::Loading);
        assert_eq!(registry.get_for_render(&1), Err(RenderError::NotInteractive));
        assert_eq!(registry.enter_interactive(), Err(EnterError::PendingPipelines));
        registry.prepare(&2, || Ok::<_, ()>(SyntheticPipeline(20))).unwrap();
        registry.enter_interactive().unwrap();
        assert_eq!(registry.get_for_render(&1), Ok(&SyntheticPipeline(10)));
        assert_eq!(registry.get_for_render(&2), Ok(&SyntheticPipeline(20)));
    }

    #[test]
    fn backend_failure_cannot_publish_readiness() {
        let mut registry = PreparedPipelines::<u32, SyntheticPipeline>::new([1]);
        assert_eq!(registry.prepare(&1, || Err("backend failed")), Err(PrepareError::Backend("backend failed")));
        assert_eq!(registry.progress(), (0, 1));
        assert_eq!(registry.phase(), Phase::Failed);
        assert_eq!(registry.enter_interactive(), Err(EnterError::NotLoading));
        assert_eq!(registry.get_for_render(&1), Err(RenderError::NotInteractive));
    }

    #[test]
    fn new_registry_does_not_inherit_handles_or_readiness() {
        let mut first = PreparedPipelines::new([1]);
        first.prepare(&1, || Ok::<_, ()>(SyntheticPipeline(10))).unwrap();
        first.enter_interactive().unwrap();
        let mut second = PreparedPipelines::<u32, SyntheticPipeline>::new([1]);
        assert_eq!(second.progress(), (0, 1));
        assert_eq!(second.enter_interactive(), Err(EnterError::PendingPipelines));
        second.prepare(&1, || Ok::<_, ()>(SyntheticPipeline(99))).unwrap();
        second.enter_interactive().unwrap();
        assert_eq!(second.get_for_render(&1), Ok(&SyntheticPipeline(99)));
    }
}
