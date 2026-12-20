//! Small, explicit Microsoft x64 ABI surface for native Linux. No implicit host
//! pass-through or success stubs for unknown imports.
use larp_loader::{ImportResolver, Provenance, Resolution};
use larp_pe::ImportSymbol;
use std::cell::Cell;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub mod files;
mod memory;
mod startup;
mod sync;
pub struct LinuxResolver;
thread_local! { static LAST_ERROR:Cell<u32> = const {Cell::new(0)}; }

extern "win64" fn process_id() -> u32 {
    std::process::id()
}
extern "win64" fn thread_id() -> u32 {
    unsafe extern "C" {
        fn gettid() -> i32;
    }
    // glibc returns the kernel TID of the calling Linux thread.
    unsafe { gettid() as u32 }
}
extern "win64" fn last_error() -> u32 {
    LAST_ERROR.get()
}
extern "win64" fn set_error(value: u32) {
    LAST_ERROR.set(value)
}

unsafe extern "win64" fn counter(out: *mut i64) -> i32 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    if out.is_null() {
        return 0;
    }
    let ns = EPOCH.get_or_init(Instant::now).elapsed().as_nanos();
    // The caller must provide writable LARGE_INTEGER storage.
    unsafe { out.write_unaligned(ns as i64) };
    1
}
unsafe extern "win64" fn frequency(out: *mut i64) -> i32 {
    if out.is_null() {
        return 0;
    }
    unsafe { out.write_unaligned(1_000_000_000) };
    1
}
unsafe extern "win64" fn file_time(out: *mut u64) {
    let now = SystemTime::now();
    let ticks = match now.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128 / 100,
        Err(e) => -(e.duration().as_nanos() as i128 / 100),
    };
    // FILETIME has 100 ns units since 1601 and can be aligned to four bytes.
    unsafe { out.write_unaligned((ticks + 116_444_736_000_000_000) as u64) };
}

// Each call crosses the Microsoft x64 <-> System V boundary through a
// typed shim. Only use valid buffers and allocations from this CRT family.
use std::ffi::c_void;
macro_rules! crt_shim {
    ($name:ident ($($arg:ident:$ty:ty),*) -> $ret:ty) => {
        unsafe extern "win64" fn $name($($arg:$ty),*) -> $ret {
            unsafe extern "C" { fn $name($($arg:$ty),*) -> $ret; }
            unsafe { $name($($arg),*) }
        }
    };
}
crt_shim!(realloc(p:*mut c_void,n:usize)->*mut c_void);
crt_shim!(malloc(size:usize)->*mut c_void);
crt_shim!(calloc(count:usize,size:usize)->*mut c_void);
crt_shim!(free(block:*mut c_void)->());
crt_shim!(memcpy(dst:*mut c_void,src:*const c_void,n:usize)->*mut c_void);
crt_shim!(memmove(dst:*mut c_void,src:*const c_void,n:usize)->*mut c_void);
crt_shim!(memset(dst:*mut c_void,value:i32,n:usize)->*mut c_void);
crt_shim!(memcmp(a:*const c_void,b:*const c_void,n:usize)->i32);
crt_shim!(memchr(src:*const c_void,value:i32,n:usize)->*mut c_void);

// Writer side of the SRW lock. Windows x64 uses one pointer-sized, aligned
// word initialized to zero. All contenders share a parking mutex, so a
// release cannot be missed between testing the word and going to sleep.
use std::sync::{
    Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
};
static PARK: Mutex<()> = Mutex::new(());
static WAKE: Condvar = Condvar::new();
unsafe extern "win64" fn acquire_exclusive(word: *mut usize) {
    let lock = unsafe { AtomicUsize::from_ptr(word) };
    let take = || {
        lock.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    };
    if take() {
        return;
    }
    let mut guard = PARK.lock().unwrap_or_else(|e| e.into_inner());
    while !take() {
        guard = WAKE.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}
unsafe extern "win64" fn release_exclusive(word: *mut usize) {
    let _guard = PARK.lock().unwrap_or_else(|e| e.into_inner());
    unsafe { AtomicUsize::from_ptr(word) }.store(0, Ordering::Release);
    WAKE.notify_all();
}

// Follow the attribute layout of modules/xmem.rs. Only the default CPU
// allocator is available. XMemAlloc and XMemFree can be overridden by the
// main image, so do not bind them to the default pair during DLL preflight.
extern "win64" fn xmem_alloc_default(size: usize, attributes: u64) -> *mut c_void {
    unsafe extern "C" {
        fn posix_memalign(out: *mut *mut c_void, alignment: usize, bytes: usize) -> i32;
    }
    const ALLOC_32BIT: u64 = 1 << 33;
    const MEMORY_TYPE: u64 = 0xf << 29;
    if attributes & (ALLOC_32BIT | MEMORY_TYPE) != 0 || size > isize::MAX as usize {
        return std::ptr::null_mut();
    }
    let align = 1usize << ((attributes >> 24) & 31).max(4);
    let mut address = std::ptr::null_mut();
    // posix_memalign returns a block compatible with libc free.
    if unsafe { posix_memalign(&mut address, align, size.max(1)) } != 0 {
        return std::ptr::null_mut();
    }
    address
}
unsafe extern "win64" fn xmem_free_default(address: *mut c_void, _attributes: u64) {
    unsafe { free(address) }
}

impl ImportResolver for LinuxResolver {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        let ImportSymbol::Name { name, .. } = symbol else {
            return Resolution::Missing;
        };
        let found = |address: *const ()| Resolution::Found {
            address: address as usize,
            provenance: Provenance::Hle,
        };
        if dll.eq_ignore_ascii_case("api-ms-win-crt-runtime-l1-1-0.dll") {
            return match name.as_str() {
                "_initterm" => found(startup::init as *const ()),
                "_initterm_e" => found(startup::check as *const ()),
                "_initialize_onexit_table" => found(startup::initialize as *const ()),
                "_register_onexit_function" => found(startup::register as *const ()),
                "_execute_onexit_table" => found(startup::execute as *const ()),
                "_errno" => found(startup::errno as *const ()),
                "_set_errno" => found(startup::set_errno as *const ()),
                _ => Resolution::Missing,
            };
        }
        if dll.eq_ignore_ascii_case("xmem.dll") {
            return match name.as_str() {
                "XMemAllocDefault" => found(xmem_alloc_default as *const ()),
                "XMemFreeDefault" => found(xmem_free_default as *const ()),
                _ => Resolution::Missing,
            };
        }
        if dll.eq_ignore_ascii_case("api-ms-win-crt-heap-l1-1-0.dll") {
            return match name.as_str() {
                "malloc" => found(malloc as *const ()),
                "realloc" => found(realloc as *const ()),
                "_aligned_malloc" => found(memory::aligned as *const ()),
                "calloc" | "_calloc_base" => found(calloc as *const ()),
                "free" | "_free_base" | "_aligned_free" => found(free as *const ()),
                _ => Resolution::Missing,
            };
        }
        if dll.eq_ignore_ascii_case("vcruntime140.dll") {
            return match name.as_str() {
                "memcpy" => found(memcpy as *const ()),
                "memmove" => found(memmove as *const ()),
                "memset" => found(memset as *const ()),
                "memcmp" => found(memcmp as *const ()),
                "memchr" => found(memchr as *const ()),
                _ => Resolution::Missing,
            };
        }
        let (group, address) = match name.as_str() {
            "CreateFileW" => ("file", files::open as *const ()),
            "ReadFile" => ("file", files::read as *const ()),
            "SetFilePointerEx" => ("file", files::seek as *const ()),
            "GetFileSizeEx" => ("file", files::size as *const ()),
            "CloseHandle" => ("handle", files::close as *const ()),
            "GetProcessHeap" => ("heap", memory::heap as *const ()),
            "HeapAlloc" => ("heap", memory::allocate as *const ()),
            "HeapReAlloc" => ("heap", memory::resize as *const ()),
            "HeapFree" => ("heap", memory::release as *const ()),
            "VirtualAlloc" => ("memory", memory::virtual_alloc as *const ()),
            "VirtualFree" => ("memory", memory::virtual_free as *const ()),
            "TlsAlloc" => ("processthreads", startup::tls_alloc as *const ()),
            "TlsGetValue" => ("processthreads", startup::tls_get as *const ()),
            "TlsSetValue" => ("processthreads", startup::tls_set as *const ()),
            "TlsFree" => ("processthreads", startup::tls_free as *const ()),
            "GetCurrentProcess" => ("processthreads", startup::process as *const ()),
            "GetCurrentThread" => ("processthreads", startup::current_thread as *const ()),
            "FlsAlloc" => ("fibers", startup::fls_alloc as *const ()),
            "FlsSetValue" => ("fibers", startup::fls_set as *const ()),
            "FlsGetValue" => ("fibers", startup::fls_get as *const ()),
            "FlsFree" => ("fibers", startup::fls_free as *const ()),
            "GetTickCount64" => ("sysinfo", startup::ticks as *const ()),
            "GetTickCount" => ("sysinfo", startup::ticks32 as *const ()),
            "Sleep" => ("synch", startup::sleep as *const ()),
            "InitializeSRWLock" => ("synch", sync::initialize_srw as *const ()),
            "TryAcquireSRWLockExclusive" => ("synch", sync::try_exclusive as *const ()),
            "TryAcquireSRWLockShared" => ("synch", sync::try_shared as *const ()),
            "AcquireSRWLockShared" => ("synch", sync::shared as *const ()),
            "ReleaseSRWLockShared" => ("synch", sync::release_shared as *const ()),
            "InitializeCriticalSection" => ("synch", sync::init as *const ()),
            "InitializeCriticalSectionAndSpinCount" => ("synch", sync::init_spin as *const ()),
            "InitializeCriticalSectionEx" => ("synch", sync::init_ex as *const ()),
            "EnterCriticalSection" => ("synch", sync::enter as *const ()),
            "TryEnterCriticalSection" => ("synch", sync::try_enter as *const ()),
            "LeaveCriticalSection" => ("synch", sync::leave as *const ()),
            "DeleteCriticalSection" => ("synch", sync::delete as *const ()),
            "InitializeSListHead" => ("interlocked", sync::slist as *const ()),
            "InterlockedPushEntrySList" => ("interlocked", sync::push as *const ()),
            "InterlockedPopEntrySList" => ("interlocked", sync::pop as *const ()),
            "InterlockedFlushSList" => ("interlocked", sync::flush as *const ()),
            "QueryDepthSList" => ("interlocked", sync::depth as *const ()),
            "AcquireSRWLockExclusive" => ("synch", acquire_exclusive as *const ()),
            "ReleaseSRWLockExclusive" => ("synch", release_exclusive as *const ()),
            "GetCurrentProcessId" => ("processthreads", process_id as *const ()),
            "GetCurrentThreadId" => ("processthreads", thread_id as *const ()),
            "GetSystemTimeAsFileTime" => ("sysinfo", file_time as *const ()),
            "GetLastError" => ("errorhandling", last_error as *const ()),
            "SetLastError" => ("errorhandling", set_error as *const ()),
            "QueryPerformanceCounter" => ("profile", counter as *const ()),
            "QueryPerformanceFrequency" => ("profile", frequency as *const ()),
            _ => return Resolution::Missing,
        };
        let version = if name == "Sleep" { "1-2-0" } else { "1-1-0" };
        if !dll.eq_ignore_ascii_case("kernel32.dll")
            && !dll.eq_ignore_ascii_case(&format!("api-ms-win-core-{group}-l{version}.dll"))
        {
            return Resolution::Missing;
        }
        found(address)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counters_and_thread_state() {
        let (mut a, mut b, mut hz) = (0, 0, 0);
        unsafe {
            assert_eq!(frequency(&mut hz), 1);
            assert_eq!(counter(&mut a), 1);
            assert_eq!(counter(&mut b), 1);
            assert_eq!(counter(std::ptr::null_mut()), 0);
        }
        assert!(b >= a && hz == 1_000_000_000);
        set_error(42);
        let parent = thread_id();
        std::thread::spawn(move || {
            assert_ne!(thread_id(), parent);
            assert_eq!(last_error(), 0);
            set_error(3);
        })
        .join()
        .unwrap();
        assert_eq!(last_error(), 42);
    }

    #[test]
    fn crt_buffers_cross_abis() {
        unsafe {
            let p = calloc(8, 1);
            let q = malloc(8);
            assert!(!p.is_null() && !q.is_null());
            assert_eq!(memchr(p, 0, 8), p);
            memset(q, 65, 8);
            memcpy(p, q, 4);
            memmove(p.add(1), p, 4);
            assert_eq!(memcmp(p, q, 5), 0);
            assert_eq!(memchr(p, 0, 8), p.add(5));
            free(p);
            free(q);
        }
        let name = ImportSymbol::Name {
            hint: 0,
            name: "free".into(),
        };
        assert!(matches!(
            LinuxResolver.resolve("kernel32.dll", &name),
            Resolution::Missing
        ));
    }

    #[test]
    fn exclusive_lock_serializes_threads() {
        let lock = AtomicUsize::new(0);
        let count = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..1000 {
                        unsafe { acquire_exclusive(lock.as_ptr()) }
                        count.store(count.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
                        unsafe { release_exclusive(lock.as_ptr()) }
                    }
                });
            }
        });
        assert_eq!(count.into_inner(), 4000);
    }

    #[test]
    fn xmem_default_alignment_and_limits() {
        for exponent in [0u64, 4, 8, 12, 16] {
            let attr = exponent << 24;
            let p = xmem_alloc_default(97, attr);
            assert!(!p.is_null());
            assert_eq!((p as usize) % (1usize << exponent.max(4)), 0);
            unsafe {
                p.write_bytes(42, 97);
                xmem_free_default(p, attr);
            }
        }
        assert!(xmem_alloc_default(97, 1 << 33).is_null());
        assert!(xmem_alloc_default(97, 1 << 29).is_null());
        assert!(xmem_alloc_default(usize::MAX, 0).is_null());
        let symbol = ImportSymbol::Name {
            hint: 0,
            name: "XMemAlloc".into(),
        };
        assert_eq!(
            LinuxResolver.resolve("xmem.dll", &symbol),
            Resolution::Missing
        );
    }
}

mod services;
pub use services::{Bindings, Service};
