//! Explicit, immutable mounts backed by already opened regular files.
//! Guest paths are virtual keys, never paths to be opened by the host.
//! Only synchronous OPEN_EXISTING reads are supported.
use super::{c_void, set_error};
use std::{
    collections::BTreeMap,
    fs::File,
    io,
    os::fd::AsRawFd,
    sync::{Arc, Mutex},
};
struct Cursor {
    file: Arc<File>,
    offset: u64,
}
struct Files {
    mounted: BTreeMap<String, Arc<File>>,
    open: BTreeMap<usize, Cursor>,
    next: usize,
}
static FILES: Mutex<Files> = Mutex::new(Files {
    mounted: BTreeMap::new(),
    open: BTreeMap::new(),
    next: 0x10000,
});
fn key(s: &str) -> Option<String> {
    let name = s.replace('\\', "/").to_ascii_lowercase();
    if name.contains([':', '\0']) || name.split('/').any(|s| matches!(s, "" | "." | "..")) {
        None
    } else {
        Some(name)
    }
}
pub struct Mount(String);
impl Drop for Mount {
    fn drop(&mut self) {
        FILES.lock().unwrap().mounted.remove(&self.0);
    }
}
/// Keep the returned guard while new opens should be permitted.
pub fn mount_read_only(name: &str, file: File) -> io::Result<Mount> {
    let name = key(name).ok_or(io::ErrorKind::InvalidInput)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut files = FILES.lock().unwrap();
    if files.mounted.contains_key(&name) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    files.mounted.insert(name.clone(), Arc::new(file));
    Ok(Mount(name))
}
fn fail(code: u32) -> i32 {
    set_error(code);
    0
}
pub(super) unsafe extern "win64" fn open(
    path: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    creation: u32,
    flags: u32,
    template: usize,
) -> usize {
    let invalid = usize::MAX;
    if path.is_null()
        || access != 0x8000_0000
        || share & 1 == 0
        || !security.is_null()
        || creation != 3
        || flags & !(0x80 | 0x0800_0000 | 0x1000_0000) != 0
        || template != 0
    {
        fail(50);
        return invalid;
    }
    let Some(len) = (0..32768).find(|&i| unsafe { path.add(i).read() == 0 }) else {
        fail(206);
        return invalid;
    };
    let Some(name) = String::from_utf16(unsafe { std::slice::from_raw_parts(path, len) })
        .ok()
        .and_then(|n| key(&n))
    else {
        fail(123);
        return invalid;
    };
    let mut files = FILES.lock().unwrap();
    let Some(file) = files.mounted.get(&name).cloned() else {
        fail(2);
        return invalid;
    };
    let id = files.next;
    let Some(next) = id.checked_add(1) else {
        fail(4);
        return invalid;
    };
    files.next = next;
    files.open.insert(id, Cursor { file, offset: 0 });
    id
}
pub(super) extern "win64" fn close(id: usize) -> i32 {
    if FILES.lock().unwrap().open.remove(&id).is_some() {
        1
    } else {
        fail(6)
    }
}
pub(super) unsafe extern "win64" fn size(id: usize, out: *mut i64) -> i32 {
    if out.is_null() {
        return fail(87);
    }
    let files = FILES.lock().unwrap();
    let Some(c) = files.open.get(&id) else {
        return fail(6);
    };
    let Ok(m) = c.file.metadata() else {
        return fail(5);
    };
    unsafe { out.write_unaligned(m.len() as i64) };
    1
}
pub(super) unsafe extern "win64" fn seek(id: usize, delta: i64, out: *mut i64, method: u32) -> i32 {
    let mut files = FILES.lock().unwrap();
    let Some(c) = files.open.get_mut(&id) else {
        return fail(6);
    };
    let base = match method {
        0 => 0,
        1 => c.offset,
        2 => match c.file.metadata() {
            Ok(m) => m.len(),
            Err(_) => return fail(5),
        },
        _ => return fail(87),
    };
    let Some(pos) = base
        .checked_add_signed(delta)
        .filter(|&v| v <= i64::MAX as u64)
    else {
        return fail(131);
    };
    c.offset = pos;
    if !out.is_null() {
        unsafe { out.write_unaligned(pos as i64) }
    }
    1
}
pub(super) unsafe extern "win64" fn read(
    id: usize,
    buf: *mut u8,
    count: u32,
    out: *mut u32,
    overlapped: *mut c_void,
) -> i32 {
    if out.is_null() {
        return fail(87);
    }
    unsafe { out.write_unaligned(0) };
    if !overlapped.is_null() || (count != 0 && buf.is_null()) {
        return fail(87);
    }
    let mut files = FILES.lock().unwrap();
    let Some(c) = files.open.get_mut(&id) else {
        return fail(6);
    };
    if count == 0 {
        return 1;
    }
    // Win64 allows an uninitialized destination. Do not form a Rust
    // reference to those bytes before the kernel initializes them.
    let n = unsafe {
        libc::pread(
            c.file.as_raw_fd(),
            buf.cast(),
            count as usize,
            c.offset as i64,
        )
    };
    if n < 0 {
        return fail(30);
    }
    c.offset += n as u64;
    unsafe { out.write_unaligned(n as u32) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_mount_and_independent_cursors() {
        let file = File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        let guard = mount_read_only("data/test", file).unwrap();
        let load = |s: &str| {
            let wide: Vec<_> = s.encode_utf16().chain([0]).collect();
            unsafe { open(wide.as_ptr(), 1 << 31, 1, std::ptr::null(), 3, 0, 0) }
        };
        assert_eq!(load("../data/test"), usize::MAX);
        let a = load("DATA\\test");
        let b = load("data/test");
        drop(guard);
        assert_eq!(load("data/test"), usize::MAX);
        let mut n = 0;
        let mut len = 0;
        let mut buf = [0u8; 8];
        unsafe {
            assert_eq!(size(a, &mut len), 1);
            assert!(len > 8);
            assert_eq!(seek(a, -2, std::ptr::null_mut(), 2), 1);
            assert_eq!(
                read(a, buf.as_mut_ptr(), 8, &mut n, std::ptr::null_mut()),
                1
            );
            assert_eq!(n, 2);
            assert_eq!(
                read(b, buf.as_mut_ptr(), 8, &mut n, std::ptr::null_mut()),
                1
            );
            assert_eq!(&buf, b"[package");
        }
        assert_eq!(close(a), 1);
        assert_eq!(close(a), 0);
        assert_eq!(close(b), 1);
    }
}
