//! Win64 startup services. Callback arguments must be trusted Win64 functions.
//! Neither the PE inspector nor the restricted interpreter calls guest callbacks.
use super::{c_void, set_error};
use std::{
    cell::UnsafeCell,
    collections::HashMap,
    sync::Mutex,
    thread::{self, ThreadId},
    time::Duration,
};

type Cleanup = unsafe extern "win64" fn(*mut c_void);
#[derive(Default)]
struct Slot {
    cleanup: Option<Cleanup>,
    values: HashMap<ThreadId, usize>,
}
// One implicit fiber per host thread. Separate namespaces, with values
// removed from all threads before reusing an index.
static TLS: Mutex<Vec<Option<Slot>>> = Mutex::new(Vec::new());
static FLS: Mutex<Vec<Option<Slot>>> = Mutex::new(Vec::new());
struct Detach(ThreadId);
thread_local! {
    static THREAD: Detach = Detach(thread::current().id());
    static ERRNO: UnsafeCell<i32> = const {UnsafeCell::new(0)};
}
impl Drop for Detach {
    fn drop(&mut self) {
        for table in [&TLS, &FLS] {
            let mut calls = Vec::new();
            for slot in table.lock().unwrap().iter_mut().flatten() {
                if let (Some(f), Some(v)) = (slot.cleanup, slot.values.remove(&self.0)) {
                    calls.push((f, v));
                }
            }
            for (f, v) in calls {
                unsafe { f(v as *mut c_void) }
            }
        }
    }
}
type Table = Mutex<Vec<Option<Slot>>>;
fn alloc(table: &Table, cleanup: Option<Cleanup>, limit: usize) -> u32 {
    let mut slots = table.lock().unwrap();
    let index = slots
        .iter()
        .position(Option::is_none)
        .unwrap_or(slots.len());
    if index == limit {
        set_error(8);
        return u32::MAX;
    }
    if index == slots.len() {
        slots.push(None)
    }
    slots[index] = Some(Slot {
        cleanup,
        ..Default::default()
    });
    index as u32
}
fn get(table: &Table, index: u32) -> *mut c_void {
    let id = thread::current().id();
    let slots = table.lock().unwrap();
    let Some(Some(slot)) = slots.get(index as usize) else {
        set_error(87);
        return std::ptr::null_mut();
    };
    set_error(0);
    slot.values.get(&id).copied().unwrap_or(0) as *mut c_void
}
fn set(table: &Table, index: u32, value: *mut c_void) -> i32 {
    let Ok(id) = THREAD.try_with(|v| v.0) else {
        set_error(87);
        return 0;
    };
    let mut slots = table.lock().unwrap();
    let Some(Some(slot)) = slots.get_mut(index as usize) else {
        set_error(87);
        return 0;
    };
    if value.is_null() {
        slot.values.remove(&id);
    } else {
        slot.values.insert(id, value as usize);
    }
    1
}
fn release(table: &Table, index: u32) -> i32 {
    let slot = table
        .lock()
        .unwrap()
        .get_mut(index as usize)
        .and_then(Option::take);
    let Some(slot) = slot else {
        set_error(87);
        return 0;
    };
    if let Some(f) = slot.cleanup {
        for v in slot.values.into_values() {
            unsafe { f(v as *mut c_void) }
        }
    }
    1
}
pub(super) extern "win64" fn tls_alloc() -> u32 {
    alloc(&TLS, None, 1088)
}
pub(super) extern "win64" fn tls_get(i: u32) -> *mut c_void {
    get(&TLS, i)
}
pub(super) extern "win64" fn tls_set(i: u32, v: *mut c_void) -> i32 {
    set(&TLS, i, v)
}
pub(super) extern "win64" fn tls_free(i: u32) -> i32 {
    release(&TLS, i)
}
pub(super) unsafe extern "win64" fn fls_alloc(cb: Option<Cleanup>) -> u32 {
    alloc(&FLS, cb, 128)
}
pub(super) extern "win64" fn fls_get(i: u32) -> *mut c_void {
    get(&FLS, i)
}
pub(super) extern "win64" fn fls_set(i: u32, v: *mut c_void) -> i32 {
    set(&FLS, i, v)
}
pub(super) extern "win64" fn fls_free(i: u32) -> i32 {
    release(&FLS, i)
}
pub(super) extern "win64" fn errno() -> *mut i32 {
    ERRNO.with(UnsafeCell::get)
}
pub(super) extern "win64" fn set_errno(v: i32) -> i32 {
    unsafe { errno().write(v) };
    0
}

pub(super) extern "win64" fn sleep(ms: u32) {
    match ms {
        0 => thread::yield_now(),
        u32::MAX => loop {
            thread::park()
        },
        n => thread::sleep(Duration::from_millis(n.into())),
    }
}
pub(super) extern "win64" fn ticks() -> u64 {
    unsafe extern "C" {
        fn clock_gettime(clock: i32, out: *mut [i64; 2]) -> i32;
    }
    let mut t = [0; 2];
    // CLOCK_BOOTTIME includes time spent suspended on Linux x86-64.
    if unsafe { clock_gettime(7, &mut t) } != 0 {
        set_error(1);
        return 0;
    }
    t[0] as u64 * 1000 + t[1] as u64 / 1_000_000
}
pub(super) extern "win64" fn ticks32() -> u32 {
    ticks() as u32
}
pub(super) extern "win64" fn process() -> isize {
    -1
}
pub(super) extern "win64" fn current_thread() -> isize {
    -2
}

type Init = Option<unsafe extern "win64" fn()>;
type Check = Option<unsafe extern "win64" fn() -> i32>;
pub(super) unsafe extern "win64" fn init(mut first: *const Init, end: *const Init) {
    while first < end {
        if let Some(f) = unsafe { first.read() } {
            unsafe { f() }
        }
        first = unsafe { first.add(1) };
    }
}
pub(super) unsafe extern "win64" fn check(mut first: *const Check, end: *const Check) -> i32 {
    while first < end {
        if let Some(f) = unsafe { first.read() } {
            let result = unsafe { f() };
            if result != 0 {
                return result;
            }
        }
        first = unsafe { first.add(1) };
    }
    0
}

// The three pointer fields match the Win64 CRT onexit table. Detach an
// array while holding the lock, then run it backwards without the lock.
#[repr(C)]
#[derive(Default)]
pub(super) struct OnExit {
    begin: *mut Check,
    next: *mut Check,
    end: *mut Check,
}
static EXIT_LOCK: Mutex<()> = Mutex::new(());
pub(super) unsafe extern "win64" fn initialize(t: *mut OnExit) -> i32 {
    if t.is_null() {
        return -1;
    }
    let _guard = EXIT_LOCK.lock().unwrap();
    unsafe { t.write(OnExit::default()) };
    0
}
pub(super) unsafe extern "win64" fn register(t: *mut OnExit, f: Check) -> i32 {
    if t.is_null() || f.is_none() {
        return -1;
    }
    let _guard = EXIT_LOCK.lock().unwrap();
    let table = unsafe { &mut *t };
    if table.next == table.end {
        unsafe extern "C" {
            fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
        }
        let n = if table.begin.is_null() {
            0
        } else {
            (unsafe { table.next.offset_from(table.begin) }) as usize
        };
        let capacity = n.saturating_mul(2).max(8);
        let Some(bytes) = capacity.checked_mul(size_of::<Check>()) else {
            return -1;
        };
        let p = unsafe { realloc(table.begin.cast(), bytes) }.cast::<Check>();
        if p.is_null() {
            return -1;
        }
        table.begin = p;
        table.next = unsafe { p.add(n) };
        table.end = unsafe { p.add(capacity) };
    }
    unsafe {
        table.next.write(f);
        table.next = table.next.add(1)
    }
    0
}
pub(super) unsafe extern "win64" fn execute(t: *mut OnExit) -> i32 {
    if t.is_null() {
        return -1;
    }
    loop {
        let mut list = {
            let _guard = EXIT_LOCK.lock().unwrap();
            unsafe { std::mem::take(&mut *t) }
        };
        if list.begin.is_null() {
            return 0;
        }
        while list.next != list.begin {
            list.next = unsafe { list.next.sub(1) };
            if let Some(f) = unsafe { list.next.read() } {
                unsafe { f() };
            }
        }
        unsafe { super::free(list.begin.cast()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    #[test]
    fn per_thread_slots_and_detach() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "win64" fn clean(p: *mut c_void) {
            COUNT.fetch_add(p as usize, SeqCst);
        }
        let t = tls_alloc();
        let f = unsafe { fls_alloc(Some(clean)) };
        tls_set(t, 5usize as _);
        fls_set(f, 7usize as _);
        thread::spawn(move || {
            assert!(tls_get(t).is_null());
            assert!(fls_get(f).is_null());
            tls_set(t, 6usize as _);
            fls_set(f, 3usize as _);
        })
        .join()
        .unwrap();
        assert_eq!(COUNT.load(SeqCst), 3);
        assert_eq!(tls_get(t) as usize, 5);
        assert_eq!(tls_free(t), 1);
        assert_eq!(tls_free(t), 0);
        assert_eq!(super::super::last_error(), 87);
        let i = tls_alloc();
        assert!(tls_get(i).is_null());
        tls_free(i);
        assert_eq!(fls_free(f), 1);
        assert_eq!(COUNT.load(SeqCst), 10);
    }
    #[test]
    fn init_failure_stops_and_exit_runs_in_reverse() {
        static ORDER: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "win64" fn a() -> i32 {
            ORDER
                .fetch_update(SeqCst, SeqCst, |v| Some(v * 10 + 1))
                .unwrap();
            7
        }
        unsafe extern "win64" fn b() -> i32 {
            ORDER
                .fetch_update(SeqCst, SeqCst, |v| Some(v * 10 + 2))
                .unwrap();
            0
        }
        let list: [Check; 3] = [None, Some(a), Some(b)];
        unsafe {
            assert_eq!(check(list.as_ptr(), list.as_ptr().add(3)), 7);
            assert_eq!(ORDER.load(SeqCst), 1);
            let mut table = OnExit::default();
            assert_eq!(initialize(&mut table), 0);
            assert_eq!(register(&mut table, Some(a)), 0);
            assert_eq!(register(&mut table, Some(b)), 0);
            assert_eq!(execute(&mut table), 0);
            assert_eq!(execute(&mut table), 0);
            assert_eq!(ORDER.load(SeqCst), 121);
        }
    }
    #[test]
    fn elapsed_and_errno() {
        let start = ticks();
        sleep(3);
        assert!(ticks() >= start + 2);
        set_errno(30);
        thread::spawn(|| set_errno(9)).join().unwrap();
        assert_eq!(unsafe { errno().read() }, 30);
    }
}
