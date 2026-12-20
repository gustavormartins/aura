//! Built-in data-only PE32+ with a normal import, delay import, TLS and DIR64.
//! Calls two known Win64 functions and consumes an embedded GFX10 end program.
use anyhow::{Result, ensure};
use larp_hle::linux::LinuxResolver;
use larp_loader::{ImportResolver, Resolution, linux::StagedImage};
use larp_pe::ImportSymbol;
use std::path::Path;

const BASE: u64 = 0x140000000;

fn fixture() -> Vec<u8> {
    let mut b = vec![0; 0x600];
    b[..2].copy_from_slice(b"MZ");
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    for (at, value) in [
        (0x84, 0x8664u16),
        (0x86, 1),
        (0x94, 240),
        (0x98, 0x20b),
        (0xdc, 3),
    ] {
        b[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let dirs = 0x98 + 112;
    for (at, value) in [
        (0x3c, 0x80u32),
        (0xb8, 0x1000),
        (0xbc, 0x200),
        (0xd0, 0x2000),
        (0xd4, 0x200),
        (0x104, 16),
        (dirs + 8, 0x1000),
        (dirs + 12, 40),
        (dirs + 40, 0x11a0),
        (dirs + 44, 12),
        (dirs + 72, 0x1160),
        (dirs + 76, 40),
        (dirs + 104, 0x1040),
        (dirs + 108, 64),
        (0x190, 0x1000),
        (0x194, 0x1000),
        (0x198, 0x400),
        (0x19c, 0x200),
        (0x1ac, 0xc0000040),
        (0x200, 0x10a0),
        (0x20c, 0x1080),
        (0x210, 0x10c0),
        (0x240, 1),
        (0x244, 0x1080),
        (0x24c, 0x10d0),
        (0x250, 0x10b0),
        (0x380, 4),
        (0x3a0, 0x1000),
        (0x3a4, 12),
        (0x3a8, 0xa168a160),
        (0x3c0, 0xbf810000),
    ] {
        b[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    for (at, value) in [
        (0xb0, BASE),
        (0x2a0, 0x10e0),
        (0x2b0, 0x1100),
        (0x360, BASE + 0x11c0),
        (0x368, BASE + 0x11c4),
    ] {
        b[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    for (at, name) in [
        (0x188, ".probe"),
        (0x280, "kernel32.dll"),
        (0x2e2, "GetCurrentProcessId"),
        (0x302, "GetCurrentThreadId"),
    ] {
        b[at..at + name.len()].copy_from_slice(name.as_bytes());
    }
    b
}

fn read_id(image: &StagedImage, slot: usize, name: &str) -> Result<u32> {
    ensure!(
        matches!(name, "GetCurrentProcessId" | "GetCurrentThreadId"),
        "unknown probe signature"
    );
    let symbol = ImportSymbol::Name {
        hint: 0,
        name: name.into(),
    };
    let Resolution::Found { address, .. } = LinuxResolver.resolve("kernel32.dll", &symbol) else {
        anyhow::bail!("missing probe HLE import")
    };
    ensure!(
        image.read_word(slot)? == address as u64,
        "unexpected IAT target"
    );
    // Only called for the two fixed, no-argument u32 functions in this fixture.
    let get: extern "win64" fn() -> u32 = unsafe { std::mem::transmute(address) };
    Ok(get())
}

fn validate_fixture() -> Result<[u8; 4]> {
    let image = StagedImage::stage(&fixture(), Some(BASE + 0x10000), &LinuxResolver)?;
    ensure!(
        image.missing.is_empty() && image.info.delay_imports.len() == 1,
        "unbound fixture"
    );
    ensure!(
        read_id(&image, 0x10c0, "GetCurrentProcessId")? == std::process::id(),
        "wrong process"
    );
    ensure!(
        read_id(&image, 0x10d0, "GetCurrentThreadId")? != 0,
        "missing thread"
    );
    let tls = image.tls_template()?;
    ensure!(tls.len() == 8 && tls[4..] == [0; 4], "TLS template");
    Ok(tls[..4].try_into()?)
}

pub fn run(cache: &Path) -> Result<()> {
    let code = validate_fixture()?;
    println!("Synthetic PE32+ DIR64, imports, delay imports, TLS and Win64 HLE verified");
    larp_gpu::linux::probe(&code, cache)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_fixture_binds_and_relocates() {
        assert_eq!(validate_fixture().unwrap(), 0xbf810000u32.to_le_bytes());
        let mut data = fixture();
        data[0x302] = b'X';
        let image = StagedImage::stage(&data, None, &LinuxResolver).unwrap();
        assert_eq!(image.missing.len(), 1);
        assert_eq!(image.read_word(0x10d0).unwrap(), 0);
    }
    #[test]
    fn malformed_sections_and_relocations_are_rejected() {
        for (at, value) in [
            (0x3a4, 7u32),
            (0x3a8, 0xa1683160),
            (0x3a8, 0xa168afff),
            (0x194, 0),
            (0x24c, 0x10c0),
        ] {
            let mut data = fixture();
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(StagedImage::stage(&data, Some(BASE + 0x10000), &LinuxResolver).is_err());
        }
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use larp_loader::linux::Modules;
    use larp_pe::ExportInfo;
    fn dll(target: Option<&str>) -> StagedImage {
        let mut data = fixture();
        data[0x96..0x98].copy_from_slice(&0x2000u16.to_le_bytes());
        let mut image = StagedImage::stage(&data, None, &LinuxResolver).unwrap();
        image.info.exports.push(ExportInfo {
            name: Some("Value".into()),
            ordinal: 12,
            rva: target.is_none().then_some(0x11c0),
            forward: target.map(String::from),
        });
        image
    }
    #[test]
    fn guest_export_is_metadata_not_host_code() {
        let mut libs = Modules::default();
        libs.load("a.dll", dll(Some("B.#12"))).unwrap();
        libs.load("B.DLL", dll(None)).unwrap();
        assert!(libs.load("b.dll", dll(None)).is_err());
        assert!(libs.load("../d.dll", dll(None)).is_err());
        let expected = Some(("b.dll", 0x11c0));
        let named = ImportSymbol::Name {
            name: "Value".into(),
            hint: 7,
        };
        assert_eq!(libs.lookup("A", &named).unwrap(), expected);
        assert_eq!(
            libs.lookup("b", &ImportSymbol::Ordinal(12)).unwrap(),
            expected
        );
        assert_eq!(libs.lookup("b", &ImportSymbol::Ordinal(7)).unwrap(), None);
        libs.load("c.dll", dll(Some("c.Value"))).unwrap();
        assert!(libs.lookup("c", &named).is_err());
    }
    #[test]
    fn win64_pdata_bounds_and_stack_recovery() {
        let mut data = fixture();
        // Single function at 0x1200. PUSH_NONVOL and 32 bytes of stack allocation.
        for (off, value) in [
            (0x120, 0x1220u32),
            (0x124, 12),
            (0x1ac, 0x60000020),
            (0x420, 0x1200),
            (0x424, 0x1210),
            (0x428, 0x1240),
        ] {
            data[off..off + 4].copy_from_slice(&value.to_le_bytes());
        }
        data[0x440..0x448].copy_from_slice(&[1, 5, 2, 0, 5, 0x32, 1, 0x30]);
        let image = StagedImage::stage(&data, None, &LinuxResolver).unwrap();
        let pc = BASE + 0x1205;
        assert!(image.function_at(pc).is_some());
        assert!(image.function_at(BASE + 0x1210).is_none());
        let mut stack = [0u8; 48];
        stack[40..].copy_from_slice(&(BASE + 0x1270).to_le_bytes());
        assert_eq!(image.unwind_body(pc, &stack).unwrap(), (BASE + 0x1270, 48));
        assert!(image.unwind_body(pc, &stack[..47]).is_err());
        assert!(image.unwind_body(pc - 1, &stack).is_err());
        data[0x445] = 0x0a;
        let image = StagedImage::stage(&data, None, &LinuxResolver).unwrap();
        assert!(image.unwind_body(pc, &stack).is_err());
        data[0x124] = 11;
        assert!(StagedImage::stage(&data, None, &LinuxResolver).is_err());
    }
}
