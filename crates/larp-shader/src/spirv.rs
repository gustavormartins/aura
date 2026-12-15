//! Experimental fail-closed GFX10 to SPIR-V compute emitter.
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Only a canonical, side-effect-free s_endpgm program is supported.
//! This does not infer resources, stage ABI, wave semantics or launch size.

use crate::{gfx10, ir, ShaderError};

fn unsupported() -> ShaderError {
    ShaderError::Unsupported { offset: 0, what: "experimental SPIR-V compute subset" }
}

fn op(words: &mut Vec<u32>, opcode: u16, operands: &[u32]) {
    words.push(((operands.len() as u32 + 1) << 16) | u32::from(opcode));
    words.extend_from_slice(operands);
}

/// Emit a 1x1x1 compute module for the canonical empty GFX10 program.
/// Reject all other code, including trailing bytes and unreachable code,
/// rather than silently dropping effects. The local size is synthetic.
pub fn translate_empty_compute(code: &[u8]) -> Result<Vec<u32>, ShaderError> {
    if code != 0xBF81_0000u32.to_le_bytes() {
        return Err(unsupported());
    }
    let decoded = gfx10::decode(code)?;
    if decoded.len() != 1 || decoded[0].name() != Some("s_endpgm") {
        return Err(unsupported());
    }
    let ir = ir::build(code, false, 1)?;
    if ir.blocks.len() != 1 || !ir.inputs.is_empty() ||
        !matches!(ir.blocks[0].exit, crate::ir::Exit::End) ||
        !ir.blocks[0].phis.is_empty() || ir.blocks[0].insts.len() != 1 ||
        ir.blocks[0].insts[0].name() != "s_endpgm" ||
        !ir.blocks[0].insts[0].reads.is_empty() || !ir.blocks[0].insts[0].writes.is_empty() {
        return Err(unsupported());
    }
    let mut words = vec![0x0723_0203, 0x0001_0000, 0, 5, 0];
    op(&mut words, 17, &[1]); // OpCapability Shader
    op(&mut words, 14, &[0, 1]); // Logical GLSL450
    op(&mut words, 15, &[5, 3, 0x6e69_616d, 0]); // GLCompute %3 "main"
    op(&mut words, 16, &[3, 17, 1, 1, 1]); // LocalSize
    op(&mut words, 19, &[1]); // %1 = OpTypeVoid
    op(&mut words, 33, &[2, 1]); // %2 = OpTypeFunction %1
    op(&mut words, 54, &[1, 3, 0, 2]); // %3 = OpFunction
    op(&mut words, 248, &[4]); // %4 = OpLabel
    op(&mut words, 253, &[]); // OpReturn
    op(&mut words, 56, &[]); // OpFunctionEnd
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_end_program_emits_compute_module() {
        let words = translate_empty_compute(&0xBF81_0000u32.to_le_bytes()).unwrap();
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words[3], 5);
        assert_eq!(words.last(), Some(&0x0001_0038));
    }
    #[test]
    fn nonempty_or_unknown_programs_fail_closed() {
        for code in [vec![], vec![0; 4], vec![0,0,0x81,0xbf,0,0,0,0],
                     vec![1,0,0x81,0xbf], vec![0,0,0x80,0xbf,0,0,0x81,0xbf]] {
            assert!(matches!(translate_empty_compute(&code), Err(ShaderError::Unsupported { .. })));
        }
    }
}
