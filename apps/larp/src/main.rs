//! Platform-specific implementations. Windows uses the original runtime.
//! The Linux implementation supports a restricted, interpreted PE64 subset.
#[cfg(windows)]
include!("windows_main.rs");

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::run()
}
