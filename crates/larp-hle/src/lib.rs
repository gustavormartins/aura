//! Linux resolves a limited set of Win64 imports explicitly.
//!
//! ## Windows backend
//!
//! Our implementation of the Xbox system API surface.
//!
//! A title imports from three kinds of DLLs, and each gets its own policy:
//!
//! | kind | examples | handled by |
//! |------|----------|------------|
//! | Windows API sets the console shares with PC | `api-ms-win-core-synch-*`, `ws2_32.dll` | host pass-through, overridden here where console behaviour differs (paths, memory) |
//! | console-only system APIs | `xgameruntime.dll`, `xmem.dll`, `d3d12_xs.dll` | implemented here, in [`modules`] |
//! | anything else | | an unimplemented-import stub from the loader |
//!
//! Resolution order for every import: an implementation in [`modules`],
//! then the host if [`HostPolicy`] allows that DLL, then `Missing`.

// Declare the macro-exporting module outside include! so Windows can use
// crate::hle_export without a macro-expanded absolute path.
#[cfg(windows)]
mod registry;

// Keep the existing Windows modules at crate scope.
#[cfg(windows)]
include!("windows_backend.rs");

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub mod linux;
