//! Input boundary for future native shader translation.
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Structural header checks only; full SPIR-V validation remains external.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpirvError {
    Length, Magic, Version, Bound, Schema,
}

/// Decode little-endian SPIR-V into aligned words for the Vulkan API.
/// This is not an instruction validator or a translator.
pub fn decode(bytes: &[u8]) -> Result<Vec<u32>, SpirvError> {
    if bytes.len() < 20 || bytes.len() % 4 != 0 {
        return Err(SpirvError::Length);
    }
    let words: Vec<u32> = bytes.chunks_exact(4)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
        .collect();
    if words[0] != 0x0723_0203 { return Err(SpirvError::Magic); }
    let version = words[1];
    if !(0x0001_0000..=0x0001_0600).contains(&version) || version & 0xff != 0 {
        return Err(SpirvError::Version);
    }
    if words[3] == 0 { return Err(SpirvError::Bound); }
    if words[4] != 0 { return Err(SpirvError::Schema); }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    #[test]
    fn header_roundtrip() {
        let header = [0x0723_0203, 0x0001_0000, 0, 1, 0];
        assert_eq!(decode(&bytes(&header)).unwrap(), header);
    }
    #[test]
    fn malformed_headers_are_rejected() {
        assert_eq!(decode(&[0; 19]), Err(SpirvError::Length));
        assert_eq!(decode(&[0; 21]), Err(SpirvError::Length));
        let valid = [0x0723_0203, 0x0001_0000, 0, 1, 0];
        for (index, value, error) in [
            (0, 0, SpirvError::Magic),
            (1, 0x0002_0000, SpirvError::Version),
            (1, 0x0001_0001, SpirvError::Version),
            (3, 0, SpirvError::Bound),
            (4, 1, SpirvError::Schema),
        ] {
            let mut bad = valid;
            bad[index] = value;
            assert_eq!(decode(&bytes(&bad)), Err(error));
        }
    }
}
