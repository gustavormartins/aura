//! `larp`: the command-line front end.
//!
//! Every command reads the user's own files and writes only to stdout or to
//! the user's cache directory (outside the repository).

// Keep the existing Windows modules at crate scope.
#[cfg(windows)]
include!("windows_backend.rs");

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
include!("linux.rs");
