//! Locks use the guest's aligned storage. The parking mutex serializes
//! slow paths and protects recursion state. No host handle escapes.
use super::{AtomicUsize, Ordering, PARK, WAKE, set_error, thread_id};
use std::sync::Mutex;

pub(super) unsafe extern "win64" fn initialize_srw(p: *mut usize) {
    unsafe { p.write(0) }
}
pub(super) unsafe extern "win64" fn try_exclusive(p: *mut usize) -> u8 {
    unsafe { AtomicUsize::from_ptr(p) }
        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
        .is_ok() as u8
}
// Bit 0 is the writer. Each reader adds 2.
pub(super) unsafe extern "win64" fn try_shared(p: *mut usize) -> u8 {
    unsafe { AtomicUsize::from_ptr(p) }
        .fetch_update(Ordering::Acquire, Ordering::Relaxed, |v| {
            if v & 1 != 0 { None } else { v.checked_add(2) }
        })
        .is_ok() as u8
}
pub(super) unsafe extern "win64" fn shared(p: *mut usize) {
    if unsafe { try_shared(p) } != 0 {
        return;
    }
    let mut guard = PARK.lock().unwrap();
    while unsafe { try_shared(p) } == 0 {
        guard = WAKE.wait(guard).unwrap()
    }
}
pub(super) unsafe extern "win64" fn release_shared(p: *mut usize) {
    let _guard = PARK.lock().unwrap();
    if unsafe { AtomicUsize::from_ptr(p) }.fetch_sub(2, Ordering::Release) == 2 {
        WAKE.notify_all()
    }
}

#[repr(C)]
#[derive(Default)]
pub(super) struct Critical {
    debug: usize,
    count: i32,
    depth: i32,
    owner: usize,
    event: usize,
    spin: usize,
}
const _: () = assert!(size_of::<Critical>() == 40);
pub(super) unsafe extern "win64" fn init_ex(p: *mut Critical, spin: u32, flags: u32) -> i32 {
    if p.is_null() || flags & !0x01000000 != 0 {
        set_error(87);
        return 0;
    }
    unsafe {
        p.write(Critical {
            count: -1,
            spin: spin as usize,
            ..Default::default()
        })
    };
    1
}
pub(super) unsafe extern "win64" fn init_spin(p: *mut Critical, n: u32) -> i32 {
    unsafe { init_ex(p, n, 0) }
}
pub(super) unsafe extern "win64" fn init(p: *mut Critical) {
    unsafe { init_ex(p, 0, 0) };
}
pub(super) unsafe extern "win64" fn delete(p: *mut Critical) {
    unsafe { p.write(Critical::default()) }
}
fn enter_locked(cs: &mut Critical, id: usize) -> bool {
    if cs.owner != 0 && cs.owner != id {
        return false;
    }
    cs.owner = id;
    cs.depth += 1;
    cs.count += 1;
    true
}
pub(super) unsafe extern "win64" fn try_enter(p: *mut Critical) -> i32 {
    let _guard = PARK.lock().unwrap();
    enter_locked(unsafe { &mut *p }, thread_id() as usize) as i32
}
pub(super) unsafe extern "win64" fn enter(p: *mut Critical) {
    let id = thread_id() as usize;
    let mut guard = PARK.lock().unwrap();
    while !enter_locked(unsafe { &mut *p }, id) {
        guard = WAKE.wait(guard).unwrap()
    }
}
pub(super) unsafe extern "win64" fn leave(p: *mut Critical) {
    let _guard = PARK.lock().unwrap();
    let cs = unsafe { &mut *p };
    if cs.owner != thread_id() as usize {
        set_error(288);
        return;
    }
    cs.depth -= 1;
    cs.count -= 1;
    if cs.depth == 0 {
        cs.owner = 0;
        WAKE.notify_all()
    }
}

// Internal SLIST layout is opaque. Serializing list operations avoids
// assuming host CMPXCHG16B support or packing host pointers into 48 bits.
#[repr(C, align(16))]
#[derive(Default)]
pub(super) struct List {
    head: usize,
    depth: usize,
}
static LIST: Mutex<()> = Mutex::new(());
pub(super) unsafe extern "win64" fn slist(p: *mut List) {
    unsafe { p.write(List::default()) }
}
pub(super) unsafe extern "win64" fn depth(p: *const List) -> u16 {
    let _guard = LIST.lock().unwrap();
    unsafe { (*p).depth as u16 }
}
pub(super) unsafe extern "win64" fn push(p: *mut List, node: *mut usize) -> *mut usize {
    let _guard = LIST.lock().unwrap();
    let list = unsafe { &mut *p };
    unsafe { node.write(list.head) };
    list.depth += 1;
    std::mem::replace(&mut list.head, node as usize) as _
}
pub(super) unsafe extern "win64" fn pop(p: *mut List) -> *mut usize {
    let _guard = LIST.lock().unwrap();
    let list = unsafe { &mut *p };
    let node = list.head as *mut usize;
    if !node.is_null() {
        list.head = unsafe { node.read() };
        list.depth -= 1
    }
    node
}
pub(super) unsafe extern "win64" fn flush(p: *mut List) -> *mut usize {
    let _guard = LIST.lock().unwrap();
    std::mem::take(unsafe { &mut *p }).head as _
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readers_exclude_writer() {
        let l = AtomicUsize::new(0);
        let p = l.as_ptr();
        unsafe {
            shared(p);
            assert_eq!(try_shared(p), 1);
            release_shared(p);
            assert_eq!(try_exclusive(p), 0);
            release_shared(p);
            assert_eq!(try_exclusive(p), 1);
            assert_eq!(try_shared(p), 0);
            super::super::release_exclusive(p);
        }
    }
    #[test]
    fn recursive_owner_blocks_others() {
        let mut storage = Critical::default();
        let p = &raw mut storage;
        unsafe {
            init(p);
            enter(p);
            enter(p);
            leave(p);
            let addr = p as usize;
            assert_eq!(
                std::thread::spawn(move || try_enter(addr as _))
                    .join()
                    .unwrap(),
                0
            );
            leave(p);
            assert_eq!(try_enter(p), 1);
            leave(p);
            delete(p);
        }
    }
    #[test]
    fn list_is_lifo() {
        let mut l = List::default();
        let mut a = 0;
        let mut b = 0;
        unsafe {
            slist(&mut l);
            assert!(push(&mut l, &mut a).is_null());
            assert_eq!(push(&mut l, &mut b), &raw mut a);
            assert_eq!(depth(&l), 2);
            assert_eq!(pop(&mut l), &raw mut b);
            assert_eq!(flush(&mut l), &raw mut a);
            assert_eq!(depth(&l), 0);
        }
    }
}
