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


/// Synthetic scalar compute ABI: writes the final value of s0 to a single
/// u32 storage buffer at set=0,binding=0. This is NOT the console ABI.
/// Only straight-line initialized ordinary SGPRs are accepted; SCC is
/// never read, so its unobservable writes need not be lowered.
pub fn translate_scalar_compute(code: &[u8]) -> Result<Vec<u32>, ShaderError> {
    use crate::gfx10::{Fields, Operand};
    if code.is_empty() || code.len() > 4096 { return Err(unsupported()); }
    let decoded = gfx10::decode(code)?;
    let mut next_offset = 0;
    for inst in &decoded {
        if inst.offset != next_offset { return Err(unsupported()); }
        next_offset += inst.words.len() * 4;
    }
    if next_offset != code.len() || decoded.last().and_then(|i| i.name()) != Some("s_endpgm") ||
        decoded.last().unwrap().words.as_slice() != [0xBF81_0000] {
        return Err(unsupported());
    }
    let mut reg = [None; 106];
    let mut constants = std::collections::BTreeMap::<u32,u32>::new();
    let mut declarations = Vec::new();
    let mut body = Vec::new();
    let mut next_id = 11u32;
    let mut constant = |value: u32, next_id: &mut u32| {
        *constants.entry(value).or_insert_with(|| {
            let id = *next_id; *next_id += 1;
            op(&mut declarations, 43, &[2, id, value]); // OpConstant
            id
        })
    };
    let zero = constant(0, &mut next_id);
    for inst in &decoded[..decoded.len()-1] {
        if inst.name() == Some("s_nop") { continue; }
        let Fields::Sop { dst: Some(Operand::Scalar { code: dst, dwords: 1 }), src, imm: None } =
            inst.fields(false) else { return Err(unsupported()); };
        if dst >= 106 { return Err(unsupported()); }
        let mut args = Vec::new();
        for operand in src {
            let id = match operand {
                Operand::Scalar { code, dwords: 1 } if code < 106 => reg[code as usize].ok_or_else(unsupported)?,
                Operand::Const(code @ 128..=192) => constant(u32::from(code - 128), &mut next_id),
                Operand::Const(code @ 193..=208) => constant(0u32.wrapping_sub(u32::from(code - 192)), &mut next_id),
                Operand::Literal(value) => constant(value, &mut next_id),
                _ => return Err(unsupported()),
            };
            args.push(id);
        }
        let id = match (inst.name(), args.as_slice()) {
            (Some("s_mov_b32"), [a]) => *a,
            (Some(name), [a,b]) => {
                let opcode = match name {
                    "s_add_u32" => 128, "s_sub_u32" => 130, "s_mul_i32" => 132,
                    "s_or_b32" => 197, "s_xor_b32" => 198, "s_and_b32" => 199,
                    _ => return Err(unsupported()),
                };
                let id = next_id; next_id += 1;
                op(&mut body, opcode, &[2,id,*a,*b]);
                id
            }
            _ => return Err(unsupported()),
        };
        reg[dst as usize] = Some(id);
    }
    let result = reg[0].ok_or_else(unsupported)?;
    let ir = ir::build(code, false, 1)?;
    if ir.blocks.len() != 1 || !ir.inputs.is_empty() ||
        !matches!(ir.blocks[0].exit, crate::ir::Exit::End) ||
        !ir.blocks[0].phis.is_empty() { return Err(unsupported()); }
    let mut words = vec![0x0723_0203, 0x0001_0000, 0, next_id, 0];
    op(&mut words, 17, &[1]); // Shader
    op(&mut words, 14, &[0,1]);
    op(&mut words, 15, &[5,8,0x6e69_616d,0]);
    op(&mut words, 16, &[8,17,1,1,1]);
    op(&mut words, 72, &[3,0,35,0]); // member Offset 0
    op(&mut words, 71, &[3,3]); // BufferBlock
    op(&mut words, 71, &[6,34,0]); // DescriptorSet
    op(&mut words, 71, &[6,33,0]); // Binding
    op(&mut words, 19, &[1]); // void
    op(&mut words, 21, &[2,32,0]); // uint
    op(&mut words, 30, &[3,2]); // buffer struct
    op(&mut words, 32, &[4,2,3]); // Uniform pointer to struct
    op(&mut words, 32, &[5,2,2]); // Uniform pointer to uint
    op(&mut words, 33, &[7,1]); // function type
    words.extend(declarations);
    op(&mut words, 59, &[4,6,2]); // buffer variable
    op(&mut words, 54, &[1,8,0,7]);
    op(&mut words, 248, &[9]);
    words.extend(body);
    op(&mut words, 65, &[5,10,6,zero]); // access chain to member 0
    op(&mut words, 62, &[10,result]); // store result
    op(&mut words, 253, &[]);
    op(&mut words, 56, &[]);
    Ok(words)
}

/// Synthetic input used by unit and Vulkan integration tests.
/// s0=7; s0+=5; s0*=3; s0-=4; s0|=1; s0^=1; s0&=63 => 32.
pub fn scalar_fixture() -> Vec<u8> {
    let sop2 = |opcode: u32, rhs: u32| 0x8000_0000 | (opcode << 23) | (rhs << 8);
    [0xBE80_0387, sop2(0,133), sop2(0x26,131), sop2(1,132),
     sop2(0x10,129), sop2(0x12,129), sop2(0x0e,191), 0xBF81_0000]
        .iter().flat_map(|word| word.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scalar_ops_have_real_spirv_arithmetic() {
        let words = translate_scalar_compute(&scalar_fixture()).unwrap();
        let mut ops = Vec::new();
        let mut i = 5;
        while i < words.len() {
            ops.push(words[i] & 0xffff);
            i += (words[i] >> 16) as usize;
        }
        for opcode in [128,130,132,197,198,199,62] { assert!(ops.contains(&opcode)); }
    }
    #[test]
    fn scalar_rejects_live_inputs_and_trailing_code() {
        let mut bytes = scalar_fixture();
        bytes.extend_from_slice(&[0;4]);
        assert!(translate_scalar_compute(&bytes).is_err());
        let bytes: Vec<u8> = [0x8000_8181u32,0xBF81_0000].iter().flat_map(|v| v.to_le_bytes()).collect();
        // Constants-only is valid; explicitly reading uninitialized s1 is not.
        assert!(translate_scalar_compute(&bytes).is_ok());
        let bytes: Vec<u8> = [0x8000_8101u32,0xBF81_0000].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert!(translate_scalar_compute(&bytes).is_err());
    }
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
