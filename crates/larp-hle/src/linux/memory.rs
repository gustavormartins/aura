//! Process heap and non-executable, private Linux mappings for guest data.
//! Page operations are confined to reservations made through this module.
use super::{c_void, set_error};
use std::{collections::BTreeMap, ptr::null_mut, sync::Mutex};
type Ptr = *mut c_void;
static BLOCKS: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());
static REGIONS: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());
static HANDLE: u8 = 0;
pub(super) extern "win64" fn heap() -> usize {
    (&raw const HANDLE) as usize
}
pub(super) extern "win64" fn allocate(h: usize, flags: u32, n: usize) -> Ptr {
    if h != heap() || flags & !9 != 0 {
        return null_mut();
    }
    let p = unsafe {
        if flags & 8 != 0 {
            libc::calloc(1, n.max(1))
        } else {
            libc::malloc(n.max(1))
        }
    };
    if !p.is_null() {
        BLOCKS.lock().unwrap().insert(p as usize, n);
    }
    p
}
pub(super) unsafe extern "win64" fn release(h: usize, flags: u32, p: Ptr) -> i32 {
    if h != heap() || flags & !1 != 0 || BLOCKS.lock().unwrap().remove(&(p as usize)).is_none() {
        return 0;
    }
    unsafe { libc::free(p) };
    1
}
pub(super) unsafe extern "win64" fn resize(h: usize, flags: u32, p: Ptr, n: usize) -> Ptr {
    if h != heap() || flags & !9 != 0 {
        return null_mut();
    }
    let mut blocks = BLOCKS.lock().unwrap();
    let Some(&old) = blocks.get(&(p as usize)) else {
        return null_mut();
    };
    let addr = p as usize;
    let next = unsafe { libc::realloc(p, n.max(1)) };
    if !next.is_null() {
        blocks.remove(&addr);
        if flags & 8 != 0 && n > old {
            unsafe { next.add(old).write_bytes(0, n - old) }
        }
        blocks.insert(next as usize, n);
    }
    next
}
pub(super) extern "win64" fn aligned(n: usize, align: usize) -> Ptr {
    if !align.is_power_of_two() {
        super::startup::set_errno(22);
        return null_mut();
    }
    let mut p = null_mut();
    let err = unsafe { libc::posix_memalign(&mut p, align.max(8), n.max(1)) };
    if err != 0 {
        super::startup::set_errno(err);
    }
    p
}
const PAGE: usize = 4096;
const GRANULE: usize = 65536;
const COMMIT: u32 = 0x1000;
const RESERVE: u32 = 0x2000;
fn contained(map: &BTreeMap<usize, usize>, addr: usize, len: usize) -> bool {
    map.range(..=addr)
        .next_back()
        .is_some_and(|(&base, &size)| addr - base <= size && len <= size - (addr - base))
}
fn round(n: usize, a: usize) -> Option<usize> {
    n.checked_add(a - 1).map(|v| v & !(a - 1))
}
pub(super) unsafe extern "win64" fn virtual_alloc(
    p: Ptr,
    n: usize,
    kind: u32,
    protect: u32,
) -> Ptr {
    let prot = match protect {
        1 => libc::PROT_NONE,
        2 => libc::PROT_READ,
        4 => libc::PROT_READ | libc::PROT_WRITE,
        _ => {
            set_error(87);
            return null_mut();
        }
    };
    let Some(size) = round(n, PAGE).filter(|&v| v > 0 && v <= isize::MAX as usize - GRANULE) else {
        set_error(87);
        return null_mut();
    };
    if kind == 0 || kind & !(RESERVE | COMMIT) != 0 {
        set_error(87);
        return null_mut();
    }
    let mut map = REGIONS.lock().unwrap();
    if !p.is_null() {
        if kind != COMMIT
            || !(p as usize).is_multiple_of(PAGE)
            || !contained(&map, p as usize, size)
        {
            set_error(487);
            return null_mut();
        }
        if unsafe { libc::mprotect(p, size, prot) } != 0 {
            set_error(8);
            return null_mut();
        }
        return p;
    }
    let mode = if kind & COMMIT != 0 {
        prot
    } else {
        libc::PROT_NONE
    };
    // Overreserve then trim to Windows allocation granularity.
    let raw = unsafe {
        libc::mmap(
            null_mut(),
            size + GRANULE,
            mode,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if raw == libc::MAP_FAILED {
        set_error(8);
        return null_mut();
    }
    let offset = (raw as usize).wrapping_neg() & (GRANULE - 1);
    let base = unsafe { raw.add(offset) };
    unsafe {
        if offset != 0 {
            libc::munmap(raw, offset);
        }
        libc::munmap(base.add(size), GRANULE - offset);
    }
    map.insert(base as usize, size);
    base
}
pub(super) unsafe extern "win64" fn virtual_free(p: Ptr, n: usize, kind: u32) -> i32 {
    let mut map = REGIONS.lock().unwrap();
    let key = p as usize;
    if kind == 0x8000 && n == 0 {
        if let Some(&size) = map.get(&key)
            && unsafe { libc::munmap(p, size) } == 0
        {
            map.remove(&key);
            return 1;
        }
    } else if kind == 0x4000 && key.is_multiple_of(PAGE) {
        let size = if n == 0 {
            map.get(&key).copied()
        } else {
            round(n, PAGE)
        };
        if let Some(len) = size
            && contained(&map, key, len)
            && unsafe {
                libc::madvise(p, len, libc::MADV_DONTNEED) == 0
                    && libc::mprotect(p, len, libc::PROT_NONE) == 0
            }
        {
            return 1;
        }
    }
    set_error(487);
    0
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn heap_growth_and_foreign_blocks() {
        unsafe {
            let p = allocate(heap(), 8, 16);
            assert!(!p.is_null());
            p.cast::<u8>().write(42);
            let q = resize(heap(), 8, p, 64);
            assert!(!q.is_null());
            assert_eq!(q.cast::<u8>().read(), 42);
            assert_eq!(q.cast::<u8>().add(63).read(), 0);
            assert_eq!(release(0, 0, q), 0);
            assert_eq!(release(heap(), 0, q), 1);
            assert_eq!(release(heap(), 0, q), 0);
        }
    }
    #[test]
    fn decommit_and_recommit_zeroes_data() {
        unsafe {
            assert!(virtual_alloc(null_mut(), 1, COMMIT, 0x40).is_null());
            let p = virtual_alloc(null_mut(), 8192, RESERVE, 4);
            assert!(!p.is_null());
            assert_eq!(p as usize % GRANULE, 0);
            assert!(virtual_alloc(p, 8193, COMMIT, 4).is_null());
            assert_eq!(virtual_alloc(p, 5, COMMIT, 4), p);
            p.cast::<u8>().write(77);
            assert_eq!(virtual_free(p, 1, 0x4000), 1);
            assert_eq!(virtual_alloc(p, 5, COMMIT, 4), p);
            assert_eq!(p.cast::<u8>().read(), 0);
            assert_eq!(virtual_free(p, 0, 0x8000), 1);
            assert_eq!(virtual_free(p, 0, 0x8000), 0);
        }
    }
}
