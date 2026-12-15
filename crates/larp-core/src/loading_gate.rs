//! Platform-independent readiness gate for the proposed native renderer.
//! GPL-3.0-or-later. No GPU or driver APIs are called by this module.
//!
//! A backend must route every preparation operation through this gate, report
//! readiness only after the driver has finished, and serialize phase transitions
//! with rendering. This synchronous API does not manage worker threads or caches.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Loading,
    Interactive,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareError<E> {
    NotLoading,
    UnknownPipeline,
    Backend(E),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnterError {
    NotLoading,
    PendingPipelines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderError {
    NotInteractive,
    MissingPipeline,
}

#[derive(Debug)]
pub struct LoadingGate<K> {
    phase: Phase,
    required: BTreeSet<K>,
    ready: BTreeSet<K>,
}

impl<K: Ord + Clone> LoadingGate<K> {
    /// Start a new loading session, with no inherited readiness. Cache hits
    /// must be validated by the backend during preparation.
    pub fn new(required: impl IntoIterator<Item = K>) -> Self {
        Self {
            phase: Phase::Loading,
            required: required.into_iter().collect(),
            ready: BTreeSet::new(),
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Unique completed pipelines, total unique required pipelines.
    pub fn progress(&self) -> (usize, usize) {
        (self.ready.len(), self.required.len())
    }

    /// Compile or restore a pipeline while loading. The closure must return
    /// success only when the complete pipeline is usable, not when queued.
    /// Already-ready keys never invoke the closure again.
    pub fn prepare<E>(
        &mut self,
        key: &K,
        prepare: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), PrepareError<E>> {
        if self.phase != Phase::Loading {
            return Err(PrepareError::NotLoading);
        }
        if !self.required.contains(key) {
            return Err(PrepareError::UnknownPipeline);
        }
        if self.ready.contains(key) {
            return Ok(());
        }
        match prepare() {
            Ok(()) => {
                self.ready.insert(key.clone());
                Ok(())
            }
            Err(error) => {
                self.phase = Phase::Failed;
                Err(PrepareError::Backend(error))
            }
        }
    }

    /// Only a completely prepared manifest can enter interactive rendering.
    pub fn enter_interactive(&mut self) -> Result<(), EnterError> {
        if self.phase != Phase::Loading {
            return Err(EnterError::NotLoading);
        }
        if self.ready.len() != self.required.len() {
            return Err(EnterError::PendingPipelines);
        }
        self.phase = Phase::Interactive;
        Ok(())
    }

    /// A miss exits interactive rendering before any preparation is permitted.
    /// The caller must suspend interactive frames and display loading again.
    /// This method itself never compiles or creates a pipeline.
    pub fn request(&mut self, key: K) -> Result<(), RenderError> {
        if self.phase != Phase::Interactive {
            return Err(RenderError::NotInteractive);
        }
        if self.ready.contains(&key) {
            return Ok(());
        }
        self.required.insert(key);
        self.phase = Phase::Loading;
        Err(RenderError::MissingPipeline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_work_blocks_interactive_rendering() {
        let mut gate = LoadingGate::new([1, 2, 2]);
        assert_eq!(gate.progress(), (0, 2));
        assert_eq!(gate.enter_interactive(), Err(EnterError::PendingPipelines));
        assert_eq!(gate.request(1), Err(RenderError::NotInteractive));
        gate.prepare(&1, || Ok::<_, ()>(())).unwrap();
        assert_eq!(gate.progress(), (1, 2));
        assert_eq!(gate.enter_interactive(), Err(EnterError::PendingPipelines));
        gate.prepare(&2, || Ok::<_, ()>(())).unwrap();
        gate.enter_interactive().unwrap();
        assert_eq!(gate.phase(), Phase::Interactive);
        assert_eq!(gate.request(1), Ok(()));
    }

    #[test]
    fn no_compiler_callback_runs_during_interactive_rendering() {
        let mut gate = LoadingGate::new([1]);
        gate.prepare(&1, || Ok::<_, ()>(())).unwrap();
        gate.enter_interactive().unwrap();
        assert_eq!(gate.prepare::<()>(&1, || panic!("compiler called")), Err(PrepareError::NotLoading));
        assert_eq!(gate.prepare::<()>(&2, || panic!("compiler called")), Err(PrepareError::NotLoading));
        assert_eq!(gate.request(1), Ok(()));
    }

    #[test]
    fn a_miss_returns_to_loading_before_preparation() {
        let mut gate = LoadingGate::new([1]);
        let mut compilations = 0;
        gate.prepare(&1, || { compilations += 1; Ok::<_, ()>(()) }).unwrap();
        gate.enter_interactive().unwrap();
        assert_eq!(gate.request(2), Err(RenderError::MissingPipeline));
        assert_eq!(compilations, 1);
        assert_eq!(gate.phase(), Phase::Loading);
        assert_eq!(gate.progress(), (1, 2));
        assert_eq!(gate.request(1), Err(RenderError::NotInteractive));
        assert_eq!(gate.enter_interactive(), Err(EnterError::PendingPipelines));
        gate.prepare(&2, || { compilations += 1; Ok::<_, ()>(()) }).unwrap();
        gate.enter_interactive().unwrap();
        assert_eq!(gate.request(2), Ok(()));
        assert_eq!(compilations, 2);
    }

    #[test]
    fn duplicate_ready_keys_do_not_compile_again() {
        let mut gate = LoadingGate::new([1, 1]);
        gate.prepare(&1, || Ok::<_, ()>(())).unwrap();
        gate.prepare::<()>(&1, || panic!("duplicate compilation")).unwrap();
        assert_eq!(gate.progress(), (1, 1));
        gate.enter_interactive().unwrap();
    }

    #[test]
    fn unknown_key_is_rejected_during_loading() {
        let mut gate = LoadingGate::new([1]);
        assert_eq!(gate.prepare::<()>(&2, || panic!("unknown key")), Err(PrepareError::UnknownPipeline));
        assert_eq!(gate.progress(), (0, 1));
        assert_eq!(gate.phase(), Phase::Loading);
    }

    #[test]
    fn failed_preparation_cannot_be_treated_as_ready() {
        let mut gate = LoadingGate::new([1, 2]);
        gate.prepare(&1, || Ok::<_, &str>(())).unwrap();
        assert_eq!(gate.prepare(&2, || Err("driver failure")), Err(PrepareError::Backend("driver failure")));
        assert_eq!(gate.progress(), (1, 2));
        assert_eq!(gate.phase(), Phase::Failed);
        assert_eq!(gate.enter_interactive(), Err(EnterError::NotLoading));
        assert_eq!(gate.prepare::<()>(&2, || panic!("failed session")), Err(PrepareError::NotLoading));
        assert_eq!(gate.request(1), Err(RenderError::NotInteractive));
    }

    #[test]
    fn fresh_session_never_inherits_unverified_cache_readiness() {
        let mut first = LoadingGate::new([1]);
        first.prepare(&1, || Ok::<_, ()>(())).unwrap();
        first.enter_interactive().unwrap();
        let mut second = LoadingGate::new([1]);
        assert_eq!(second.progress(), (0, 1));
        assert_eq!(second.enter_interactive(), Err(EnterError::PendingPipelines));
        second.prepare(&1, || Ok::<_, ()>(())).unwrap();
        second.enter_interactive().unwrap();
    }
}
