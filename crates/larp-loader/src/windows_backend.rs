mod console_insn;
mod crash;
mod detour;
mod hooks;
pub mod prepare;
pub mod ps5_rumble;
mod after;
pub mod callhook;
mod relocate;
mod replay;
mod stacks;
mod threads;
mod thunks;
mod tls;
#[cfg(feature = "diagnostics")]
mod tls_watch;
pub mod vehicle_notch;
mod windows;

pub use crash::{
    locate, log_crash, log_crashes_to, note_title_output, report_crashes, report_unhandled,
};
pub use after::call_after;
pub use detour::{DetourError, call_site, call_stub, detour, near_data, patch, replace};
pub use prepare::{PrepareError, PreparedImage, prepare};
pub use relocate::{MoveError, Moved, function_ends, move_data};
pub use replay::{MAX_ADDED, detour_found, replay_bytes, replay_dirty, replay_for, replay_install, replayed};
pub use hooks::{watchdog_heartbeat, watchdog_quit_flag};
pub use stacks::{dump_stacks, dump_stacks_on_schedule};
pub use threads::disable_thread_calls;
pub use thunks::UnimplementedPolicy;
pub use tls::title_tls_index;
#[cfg(feature = "diagnostics")]
pub use tls_watch::{TlsWatchCounts, tls_watch_counts};
pub use windows::{
    BindReport, LoadedImage, MissingImport, SlotError, WithTitleDlls, load, load_title_dll,
    load_title_dlls,
};

/// `DLL_PROCESS_ATTACH`, for TLS callbacks.
pub const DLL_PROCESS_ATTACH: u32 = 1;
/// `DLL_PROCESS_DETACH`.
pub const DLL_PROCESS_DETACH: u32 = 0;
