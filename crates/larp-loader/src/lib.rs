//! Platform-specific implementations. Windows uses the original runtime.
//! The Linux implementation supports a restricted, interpreted PE64 subset.
#[cfg(windows)]
include!("windows_exports.rs");

#[cfg(target_os = "linux")]
pub mod linux;
