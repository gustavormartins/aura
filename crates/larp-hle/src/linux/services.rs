//! Linux host bindings. An import can only address a known service by its IAT slot.
use larp_pe::{ImageInfo, ImportSymbol};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub enum Service {
    ProcessId,
    ProcessorCount,
    SyntheticCompute,
}

impl Service {
    pub fn lookup(dll: &str, symbol: &ImportSymbol) -> Option<Self> {
        let ImportSymbol::Name { name, .. } = symbol else {
            return None;
        };
        match (dll.to_ascii_lowercase().as_str(), name.as_str()) {
            ("kernel32.dll", "GetCurrentProcessId")
            | ("api-ms-win-core-processthreads-l1-1-0.dll", "GetCurrentProcessId") => {
                Some(Self::ProcessId)
            }
            ("aura-test.dll", "ProcessorCount") => Some(Self::ProcessorCount),
            ("aura-test.dll", "ComputeProbe") => Some(Self::SyntheticCompute),
            _ => None,
        }
    }

    pub fn invoke(self) -> Result<u64, String> {
        match self {
            Self::ProcessId => Ok(u64::from(std::process::id())),
            Self::ProcessorCount => std::thread::available_parallelism()
                .map(|n| n.get() as u64)
                .map_err(|e| e.to_string()),
            Self::SyntheticCompute => larp_gpu::linux::compute_probe()
                .map(u64::from)
                .map_err(|e| e.to_string()),
        }
    }
}

pub struct Bindings {
    pub slots: BTreeMap<u32, Service>,
    pub missing: Vec<String>,
}

impl Bindings {
    pub fn resolve(info: &ImageInfo) -> Result<Self, String> {
        let mut slots = BTreeMap::new();
        let mut missing = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for module in &info.imports {
            for entry in &module.entries {
                let slot = entry.iat_slot_rva;
                if !seen.insert(slot) || u64::from(slot) + 8 > u64::from(info.size_of_image) {
                    return Err(format!("invalid or duplicate IAT slot {slot:#x}"));
                }
                if let Some(service) = Service::lookup(&module.dll, &entry.symbol) {
                    slots.insert(slot, service);
                } else {
                    missing.push(format!("{}!{}", module.dll, entry.symbol));
                }
            }
        }
        Ok(Self { slots, missing })
    }
}
