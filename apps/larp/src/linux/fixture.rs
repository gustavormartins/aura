//! Original in-memory PE32+ fixture. The interpreter reads the entry;
//! it is never mapped executable or passed to a system loader.
pub(super) fn pe() -> Vec<u8> {
    let mut bytes = vec![0u8; 0x400];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    for (offset, value) in [
        (0x84, 0x8664u16),
        (0x86, 1),
        (0x94, 240),
        (0x96, 0x22),
        (0x98, 0x20b),
        (0xdc, 3),
    ] {
        bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
    }
    for (offset, value) in [
        (0x3c, 0x80u32),
        (0xa8, 0x1000),
        (0xb0, 0x400000),
        (0xb8, 0x1000),
        (0xbc, 0x200),
        (0xd0, 0x2000),
        (0xd4, 0x200),
        (0x104, 16),
        (0x110, 0x1100),
        (0x114, 40),
        (0x190, 0x200),
        (0x194, 0x1000),
        (0x198, 0x200),
        (0x19c, 0x200),
        (0x1ac, 0x60000020),
        (0x300, 0x1140),
        (0x30c, 0x1160),
        (0x310, 0x1150),
        (0x340, 0x1180),
        (0x350, 0x1180),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes[0x188..0x18d].copy_from_slice(b".text");
    // One RIP-relative import call at RVA 0x1000, then a return.
    bytes[0x200..0x207].copy_from_slice(&[0xff, 0x15, 0x4a, 1, 0, 0, 0xc3]);
    bytes[0x360..0x36d].copy_from_slice(b"aura-test.dll");
    bytes[0x382..0x38e].copy_from_slice(b"ComputeProbe");
    bytes
}
