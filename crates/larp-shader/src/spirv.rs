//! Experimental fail-closed GFX10 to SPIR-V compute emitter.
//! SPDX-License-Identifier: GPL-3.0-or-later
//! Synthetic test ABIs only.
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


/// Synthetic wave32 ABI: one local invocation per lane, VGPRs initially
/// zero, EXEC initially all active. No cross-lane or real console ABI.
pub fn translate_vector_compute(code: &[u8]) -> Result<Vec<u32>, ShaderError> {
    translate_structured_compute(code).or_else(|_| dispatch_compute(code,false))
}

fn translate_structured_compute(code: &[u8]) -> Result<Vec<u32>, ShaderError> {
    use crate::gfx10::{Encoding, Fields, Operand, Valu};
    if code.is_empty() || code.len() > 4096 { return Err(unsupported()); }
    let decoded = gfx10::decode(code)?;
    let mut offset=0;
    for i in &decoded {
        if i.offset!=offset { return Err(unsupported()); }
        offset+=i.words.len()*4;
    }
    if offset!=code.len() || decoded.last().map(|i|i.words.as_slice())!=Some(&[0xBF81_0000][..]) {
        return Err(unsupported());
    }
    fn constant(v:u32,n:&mut u32,d:&mut Vec<u32>)->u32 {
        let id=*n; *n+=1; op(d,43,&[2,id,v]); id
    }
    fn emit(b:&mut Vec<u32>,n:&mut u32,opcode:u16,ty:u32,args:&[u32])->u32 {
        let id=*n; *n+=1;
        let mut a=vec![ty,id]; a.extend_from_slice(args); op(b,opcode,&a); id
    }
    fn imm(o:Operand)->Option<u32> {
        match o {
            Operand::Const(c @ 128..=192)=>Some(u32::from(c-128)),
            Operand::Const(c @ 193..=208)=>Some(0u32.wrapping_sub(u32::from(c-192))),
            Operand::Literal(v)=>Some(v),
            _=>None,
        }
    }
    let mut n=22; let mut d=Vec::new(); let mut b=Vec::new();
    let zero=constant(0,&mut n,&mut d);
    let one=constant(1,&mut n,&mut d);
    let length=constant(32,&mut n,&mut d);
    let mut vg=[zero;256]; let mut sg=[None;106]; let mut scc=None;
    let mut mask=constant(u32::MAX,&mut n,&mut d);
    let lane=emit(&mut b,&mut n,61,2,&[14]);
    let lane_bit=emit(&mut b,&mut n,196,2,&[one,lane]);
    struct Merge {
        offset:usize, header:u32, label:u32, vg:[u32;256], sg:[Option<u32>;106],
        scc:Option<u32>, mask:u32,
    }

    // Recognize a bounded do-while: mov s0,1..64; body; sub s0,s0,1;
    // cmp_lg_u32 s0,0; cbranch_scc1 body. No other scalar writes in body.
    let mut region = None;
    for (end, inst) in decoded.iter().enumerate() {
        if !matches!(inst.name(),Some("s_cbranch_scc0"|"s_cbranch_scc1")) { continue; }
        let delta = inst.words[0] as i16;
        if delta >= 0 { continue; }
        let target = (inst.offset + 4).checked_add_signed(isize::from(delta)*4)
            .ok_or_else(unsupported)?;
        let start = decoded.iter().position(|x| x.offset == target).ok_or_else(unsupported)?;
        if region.is_some() || start == 0 || end < start+3 ||
            inst.name() != Some("s_cbranch_scc1") ||
            !(0xbe80_0381..=0xbe80_03c0).contains(&decoded[start-1].words[0]) ||
            decoded[end-2].words.as_slice() != [0x8080_8100] ||
            decoded[end-1].words.as_slice() != [0xbf07_8000] {
            return Err(unsupported());
        }
        region = Some((start,end));
    }
    let mut pending:Vec<Merge>=Vec::new();
    let mut loop_ids = None;
    let mut carried = Vec::new();
    let mut written_regs=[false;256];
    let mut label=16;
    for (index,i) in decoded.iter().enumerate() {
        while pending.last().is_some_and(|m|m.offset==i.offset) {
            let m=pending.pop().unwrap();
            if m.scc!=scc{return Err(unsupported());}
            op(&mut b,249,&[m.label]);op(&mut b,248,&[m.label]);
            for (new,old) in vg.iter_mut().zip(m.vg) {
                if *new!=old {*new=emit(&mut b,&mut n,245,2,&[old,m.header,*new,label]);}
            }
            for (new,old) in sg.iter_mut().zip(m.sg) {
                if *new!=old {
                    *new=Some(emit(&mut b,&mut n,245,2,&[
                        old.ok_or_else(unsupported)?,m.header,new.ok_or_else(unsupported)?,label]));
                }
            }
            if mask != m.mask {
                mask=emit(&mut b,&mut n,245,2,&[m.mask,m.header,mask,label]);
            }
            label=m.label;
        }
        if let Some((start,end)) = region {
            if index == start {
                if !pending.is_empty() { return Err(unsupported()); }
                let (header,body,cont,exit)=(n,n+1,n+2,n+3);
                n+=4;
                op(&mut b,249,&[header]);
                op(&mut b,248,&[header]);
                // Patch incoming IDs after emitting the back edge.
                let mut phi = |initial| {
                    let id=emit(&mut b,&mut n,245,2,&[initial,label,0,cont]);
                    carried.push(b.len()-2);
                    id
                };
                sg[0]=Some(phi(sg[0].ok_or_else(unsupported)?));
                mask=phi(mask);

                for x in &decoded[start..end-2] {
                    match x.fields(false) {
                        Fields::Valu(v) => if let Some(Operand::Vector{reg,..})=v.dst {
                            written_regs[reg as usize]=true;
                        },
                        Fields::Sop{dst:Some(dst),..} if dst != (Operand::Scalar{code:126,dwords:1}) =>
                            return Err(unsupported()),
                        _=>{}
                    }
                }
                for (reg,write) in vg.iter_mut().zip(written_regs) {
                    if write { *reg=phi(*reg); }
                }
                loop_ids=Some((header,cont,exit));
                op(&mut b,246,&[exit,cont,0]);
                op(&mut b,249,&[body]);
                op(&mut b,248,&[body]);
                label=body;
                scc=None;
            }
            if index == end-2 {
                if !pending.is_empty() { return Err(unsupported()); }
                let counter=sg[0].ok_or_else(unsupported)?;
                sg[0]=Some(emit(&mut b,&mut n,130,2,&[counter,one]));
                continue;
            }
            if index == end {
                let (header,cont,exit)=loop_ids.take().ok_or_else(unsupported)?;
                let mut incoming=carried.iter();
                b[*incoming.next().unwrap()]=sg[0].ok_or_else(unsupported)?;
                b[*incoming.next().unwrap()]=mask;
                for (reg,write) in vg.iter().zip(written_regs) {
                    if write { b[*incoming.next().unwrap()]=*reg; }
                }
                op(&mut b,249,&[cont]);
                op(&mut b,248,&[cont]);
                op(&mut b,250,&[scc.ok_or_else(unsupported)?,header,exit]);
                op(&mut b,248,&[exit]);
                label=exit;
                continue;
            }
        }
        let name=i.name().ok_or_else(unsupported)?;
        if name=="s_endpgm" {
            if !pending.is_empty() || index+1!=decoded.len(){return Err(unsupported());}
            break;
        }
        if matches!(name,"s_cbranch_scc0"|"s_cbranch_scc1") {
            if pending.len()>=16{return Err(unsupported());}
            let Fields::Sopp{imm}=i.fields(false) else{return Err(unsupported());};
            let delta=imm as i16;
            if delta<=0{return Err(unsupported());}
            let target=i.offset.checked_add(4+usize::try_from(delta).map_err(|_|unsupported())?*4).ok_or_else(unsupported)?;
            if !decoded.iter().any(|x|x.offset==target){return Err(unsupported());}
            if pending.last().is_some_and(|m|target>m.offset) { return Err(unsupported()); }
            if let Some((start,end))=region {
                if (index<start && target>=decoded[start].offset) ||
                    (index>=start && index<end && target>decoded[end-2].offset) {
                    return Err(unsupported());
                }
            }
            let cond=scc.ok_or_else(unsupported)?;
            let then_label=n;n+=1;let merge_label=n;n+=1;
            op(&mut b,247,&[merge_label,0]);
            let (yes,no)=if name=="s_cbranch_scc1"{(merge_label,then_label)}else{(then_label,merge_label)};
            op(&mut b,250,&[cond,yes,no]);
            op(&mut b,248,&[then_label]);
            pending.push(Merge{offset:target,header:label,label:merge_label,vg,sg,scc,mask});
            label=then_label;
            continue;
        }
        if name=="s_nop" { continue; }
        match i.fields(false) {
            Fields::Sop {dst,src,imm:None}=>{
                if name=="s_mov_b32" && dst==Some(Operand::Scalar{code:126,dwords:1}) {
                    if src.len()!=1 { return Err(unsupported()); }
                    mask=constant(imm(src[0]).ok_or_else(unsupported)?,&mut n,&mut d); continue;
                }
                let mut a=Vec::new();
                for o in src {
                    a.push(match o {
                        Operand::Scalar{code,dwords:1} if code<106=>sg[code as usize].ok_or_else(unsupported)?,
                        other=>constant(imm(other).ok_or_else(unsupported)?,&mut n,&mut d),
                    });
                }
                if dst.is_none() {
                    let opcode=match name {
                        "s_cmp_eq_u32"=>170,"s_cmp_lg_u32"=>171,"s_cmp_gt_u32"=>172,
                        "s_cmp_ge_u32"=>174,"s_cmp_lt_u32"=>176,"s_cmp_le_u32"=>178,
                        _=>return Err(unsupported()),
                    };
                    if a.len()!=2 {return Err(unsupported());}
                    scc=Some(emit(&mut b,&mut n,opcode,3,&a)); continue;
                }
                let Some(Operand::Scalar{code,dwords:1})=dst else {return Err(unsupported());};
                if code>=106 {return Err(unsupported());}
                sg[code as usize]=Some(match (name,a.as_slice()) {
                    ("s_mov_b32",[v])=>*v,
                    ("s_cselect_b32",[x,y])=>emit(&mut b,&mut n,169,2,&[scc.ok_or_else(unsupported)?,*x,*y]),
                    _=>return Err(unsupported()),
                });
            }
            Fields::Valu(v)=>{
                if !matches!(i.encoding,Encoding::Vop1|Encoding::Vop2){return Err(unsupported());}
                let Valu{dst:Some(Operand::Vector{reg,dwords:1}),src,carry:None,neg:0,abs:0,neg_hi:0,
                    opsel:0,opsel_hi:0,clamp:false,omod:0,sdwa:None,dpp:None}=v else {return Err(unsupported());};
                let mut a=Vec::new();
                for o in src {
                    a.push(match o {
                        Operand::Vector{reg,dwords:1}=>vg[reg as usize],
                        Operand::Scalar{code,dwords:1} if code<106=>sg[code as usize].ok_or_else(unsupported)?,
                        other=>constant(imm(other).ok_or_else(unsupported)?,&mut n,&mut d),
                    });
                }
                let value=match (name,a.as_slice()){
                    ("v_mov_b32",[x])=>*x,
                    (name,[x,y])=>{
                        let opcode=match name {
                            "v_add_nc_u32"=>128,"v_sub_nc_u32"=>130,
                            "v_and_b32"=>199,"v_or_b32"=>197,"v_xor_b32"=>198,
                            _=>return Err(unsupported()),
                        };
                        emit(&mut b,&mut n,opcode,2,&[*x,*y])
                    }
                    _=>return Err(unsupported()),
                };
                {
                    let m=mask;
                    let bit=emit(&mut b,&mut n,199,2,&[m,lane_bit]);
                    let enabled=emit(&mut b,&mut n,171,3,&[bit,zero]);
                    vg[reg as usize]=emit(&mut b,&mut n,169,2,&[enabled,value,vg[reg as usize]]);
                }
            }
            _=>return Err(unsupported()),
        }
    }
    let ptr=emit(&mut b,&mut n,65,8,&[13,zero,lane]); op(&mut b,62,&[ptr,vg[0]]);
    let mut w=vec![0x0723_0203,0x0001_0000,0,n,0];
    op(&mut w,17,&[1]);op(&mut w,14,&[0,1]);
    op(&mut w,15,&[5,15,0x6e69_616d,0,14]);op(&mut w,16,&[15,17,32,1,1]);
    op(&mut w,71,&[4,6,4]);op(&mut w,72,&[5,0,35,0]);op(&mut w,71,&[5,3]);
    op(&mut w,71,&[13,34,0]);op(&mut w,71,&[13,33,0]);op(&mut w,71,&[14,11,29]);
    op(&mut w,19,&[1]);op(&mut w,21,&[2,32,0]);op(&mut w,20,&[3]);w.extend(d);
    op(&mut w,28,&[4,2,length]);op(&mut w,30,&[5,4]);op(&mut w,32,&[7,2,5]);
    op(&mut w,32,&[8,2,2]);op(&mut w,32,&[9,1,2]);op(&mut w,33,&[10,1]);
    op(&mut w,59,&[7,13,2]);op(&mut w,59,&[9,14,1]);
    op(&mut w,54,&[1,15,0,10]);op(&mut w,248,&[16]);w.extend(b);op(&mut w,253,&[]);op(&mut w,56,&[]);
    Ok(w)
}
/// Synthetic fixture: 16 active lanes end at 10, 16 inactive retain 7.
pub fn vector_fixture()->Vec<u8>{
    let vop2=|op:u32,src:u32|(op<<25)|src;
    [0x7e00_0287,0xbf06_8585,0x8500_8285,0xbefe_03ff,0x0000_ffff,
      vop2(0x25,0),vop2(0x1d,129),vop2(0x1b,191),vop2(0x1c,128),vop2(0x26,150),
      0xbf85_0001,0x7e00_0280,
      0xbf06_8285,0xbf85_0001,vop2(0x25,129),
      0xbf81_0000].iter().flat_map(|w|w.to_le_bytes()).collect()
}


/// Extend the branch fixture with a three-trip loop. Switch EXEC from
/// low 16 to even lanes on trip two, then reactivate all lanes after exit.
pub fn loop_fixture() -> Vec<u8> {
    let mut code = vector_fixture();
    code.truncate(code.len()-4);
    let add = |k:u32| (0x25 << 25) | (128+k);
    let tail = [
        0xbe80_0383, // s0 = 3
        add(1),
        0xbf06_8200, // s0 == 2
        0xbf84_0005, // skip nested selection and mask change unless trip two
        0xbf85_0001,
        0x7e00_0280, // poison write, must be skipped
        0xbefe_03ff, 0x5555_5555,
        add(4),
        0x8080_8100, 0xbf07_8000, 0xbf85_fff5,
        0xbefe_03c1, add(2), 0xbf81_0000,
    ];
    code.extend(tail.iter().flat_map(|w| w.to_le_bytes()));
    code
}

/// The extended synthetic ABI reads s105 from buffer word 32, clamped to 64.
/// Words 0..32 are lane outputs. Scalar control cannot depend on VGPRs.
pub fn translate_dynamic_compute(code: &[u8]) -> Result<Vec<u32>, ShaderError> {
    dispatch_compute(code, true)
}

// Lower arbitrary edges into a structured loop. Each sweep visits instructions
// in address order. A backward edge resumes on the next sweep. The PC gates
// every write, and EXEC additionally gates vector writes.
fn dispatch_compute(code: &[u8], dynamic: bool) -> Result<Vec<u32>, ShaderError> {
    use crate::gfx10::{Encoding, Fields, Operand, Valu};
    const EXEC: usize = 126;
    const SCC: usize = 127;
    const V: usize = 128;
    const SIZE: usize = V+256;
    #[derive(Clone,Copy)]
    enum Arg { Reg(usize), Lit(u32) }
    use Arg::{Reg,Lit};
    #[derive(Clone,Copy)]
    enum Step {
        Jump(Option<(usize,bool)>,usize),
        Write(usize,u16,Arg,Arg),
        Nop,
    }
    use Step::*;
    fn arg(x: Operand, vector: bool) -> Result<Arg,ShaderError> {
        Ok(match x {
            Operand::Scalar{code,dwords:1} if code<106 || code==126 => Reg(code as usize),
            Operand::Vector{reg,dwords:1} if vector => Reg(V+reg as usize),
            Operand::Const(c @ 128..=192)=>Lit(u32::from(c-128)),
            Operand::Const(c @ 193..=208)=>Lit(0u32.wrapping_sub(u32::from(c-192))),
            Operand::Literal(v)=>Lit(v),
            _=>return Err(unsupported()),
        })
    }
    if code.is_empty() || code.len()>4096 { return Err(unsupported()); }
    let decoded=gfx10::decode(code)?;
    let mut steps=Vec::new();
    let mut offset=0;
    for i in &decoded {
        if i.offset!=offset { return Err(unsupported()); }
        offset+=i.words.len()*4;
        let name=i.name().ok_or_else(unsupported)?;
        if name=="s_endpgm" {
            if offset!=code.len() || i.words.as_slice()!=[0xbf81_0000] {return Err(unsupported());}
            break;
        }
        let step=match i.fields(false) {
            Fields::Sopp{..} if name=="s_nop"=>Nop,
            Fields::Sopp{imm}=>{
                let dest=offset.checked_add_signed(isize::from(imm as i16)*4).ok_or_else(unsupported)?;
                let target=decoded.iter().position(|x|x.offset==dest).ok_or_else(unsupported)?;
                Jump(match name {
                    "s_branch"=>None,
                    "s_cbranch_scc0"=>Some((SCC,false)),
                    "s_cbranch_scc1"=>Some((SCC,true)),
                    "s_cbranch_execz"=>Some((EXEC,false)),
                    "s_cbranch_execnz"=>Some((EXEC,true)),
                    _=>return Err(unsupported()),
                },target)
            }
            Fields::Sop{dst,src,imm:None}=>{
                let dst=match dst {
                    None=>SCC,
                    Some(Operand::Scalar{code,dwords:1}) if code<106 || code==126=>code as usize,
                    _=>return Err(unsupported()),
                };
                let opcode=match name {
                    "s_mov_b32"=>83, "s_cselect_b32"=>169,
                    "s_add_u32"=>128, "s_sub_u32"=>130,
                    "s_or_b32"=>197,"s_xor_b32"=>198,"s_and_b32"=>199,
                    "s_cmp_eq_u32"=>170,"s_cmp_lg_u32"=>171,"s_cmp_gt_u32"=>172,
                    "s_cmp_ge_u32"=>174,"s_cmp_lt_u32"=>176,"s_cmp_le_u32"=>178,
                    _=>return Err(unsupported()),
                };
                if src.len()!=if opcode==83 {1} else {2} {return Err(unsupported());}
                Write(dst,opcode,arg(src[0],false)?,if opcode==83 {Lit(0)} else {arg(src[1],false)?})
            }
            Fields::Valu(v) if matches!(i.encoding,Encoding::Vop1|Encoding::Vop2)=>{
                let Valu{dst:Some(Operand::Vector{reg,dwords:1}),src,carry:None,neg:0,abs:0,neg_hi:0,
                    opsel:0,opsel_hi:0,clamp:false,omod:0,sdwa:None,dpp:None}=v else {return Err(unsupported());};
                let opcode=match name {
                    "v_mov_b32"=>83,"v_add_nc_u32"=>128,"v_sub_nc_u32"=>130,
                    "v_and_b32"=>199,"v_or_b32"=>197,"v_xor_b32"=>198,
                    _=>return Err(unsupported()),
                };
                if src.len()!=if opcode==83 {1} else {2} {return Err(unsupported());}
                Write(V+reg as usize,opcode,arg(src[0],true)?,if opcode==83 {Lit(0)} else {arg(src[1],true)?})
            }
            _=>return Err(unsupported()),
        };
        steps.push(step);
    }
    if offset!=code.len() || decoded.len()!=steps.len()+1 {return Err(unsupported());}

    // Exhaust the scalar input domain before emitting any cycle. A budget
    // failure rejects translation, never returns a truncated GPU result.
    let mut sweeps=1usize;
    for input in 0..=if dynamic {64} else {0} {
        let mut r=[None;V];
        r[EXEC]=Some(u32::MAX);
        if dynamic {r[105]=Some(input);}
        let mut pc=0;
        let mut passes=1;
        for _ in 0..65536 {
            let Some(&step)=steps.get(pc) else {break;};
            let read=|a| match a {
                Lit(v)=>Ok(v), Reg(k) if k>=V=>Ok(0), Reg(k)=>r[k].ok_or_else(unsupported),
            };
            let mut next=pc+1;
            match step {
                Nop=>{},
                Jump(test,target)=>{
                    if match test {None=>true,Some((k,set))=>(read(Reg(k))?!=0)==set} {next=target;}
                }
                Write(dst,opcode,x,y)=>{
                    let (a,b)=(read(x)?,read(y)?);
                    if dst<V {
                        let value=match opcode {
                            83=>a, 169=>if read(Reg(SCC))?!=0 {a} else {b},
                            128=>a.wrapping_add(b),130=>a.wrapping_sub(b),
                            197=>a|b,198=>a^b,199=>a&b,
                            170=>u32::from(a==b),171=>u32::from(a!=b),172=>u32::from(a>b),
                            174=>u32::from(a>=b),176=>u32::from(a<b),178=>u32::from(a<=b),
                            _=>return Err(unsupported()),
                        };
                        if matches!(opcode,128|130|197..=199) {
                            r[SCC]=Some(u32::from(match opcode {
                                128=>value<a,130=>a>=b,_=>value!=0,
                            }));
                        }
                        r[dst]=Some(value);
                    }
                }
            }
            if next<=pc {passes+=1;}
            pc=next;
        }
        if pc!=steps.len() || passes*steps.len()>262144 {return Err(unsupported());}
        sweeps=sweeps.max(passes);
    }
    fn constant(v:u32,n:&mut u32,d:&mut Vec<u32>)->u32 {
        let id=*n; *n+=1; op(d,43,&[2,id,v]); id
    }
    fn emit(b:&mut Vec<u32>,n:&mut u32,opcode:u16,ty:u32,args:&[u32])->u32 {
        let id=*n; *n+=1;
        let mut a=vec![ty,id]; a.extend_from_slice(args); op(b,opcode,&a); id
    }

    let mut n=22;
    let mut d=Vec::new();
    let mut b=Vec::new();
    let zero=constant(0,&mut n,&mut d);
    let one=constant(1,&mut n,&mut d);
    let length=constant(if dynamic {33} else {32},&mut n,&mut d);
    let lane=emit(&mut b,&mut n,61,2,&[14]);
    let lane_bit=emit(&mut b,&mut n,196,2,&[one,lane]);
    let mut regs=[zero;SIZE];
    regs[EXEC]=constant(u32::MAX,&mut n,&mut d);
    if dynamic {
        let index=constant(32,&mut n,&mut d);
        let ptr=emit(&mut b,&mut n,65,8,&[13,zero,index]);
        let input=emit(&mut b,&mut n,61,2,&[ptr]);
        let max=constant(64,&mut n,&mut d);
        let high=emit(&mut b,&mut n,172,3,&[input,max]);
        regs[105]=emit(&mut b,&mut n,169,2,&[high,max,input]);
    }
    let mut written=[false;SIZE];
    for &step in &steps {
        if let Write(dst,_,_,_)=step {written[dst]=true;}
    }
    written[SCC]=true;
    let limit=constant(sweeps as u32,&mut n,&mut d);
    let (header,body,cont,exit)=(17,18,19,20);
    op(&mut b,249,&[header]);
    op(&mut b,248,&[header]);
    let mut patches=Vec::new();
    let mut phi=|initial| {
        let id=emit(&mut b,&mut n,245,2,&[initial,16,0,cont]);
        patches.push(b.len()-2);
        id
    };
    let mut pc=phi(zero);
    let pass=phi(zero);
    for (k,r) in regs.iter_mut().enumerate() {
        if written[k] {*r=phi(*r);}
    }
    op(&mut b,246,&[exit,cont,0]);
    op(&mut b,249,&[body]);
    op(&mut b,248,&[body]);
    let addresses:Vec<_>=(0..=steps.len()).map(|k|constant(k as u32,&mut n,&mut d)).collect();
    for (k,&step) in steps.iter().enumerate() {
        let run=emit(&mut b,&mut n,170,3,&[pc,addresses[k]]);
        let mut next=addresses[k+1];
        match step {
            Nop=>{},
            Jump(None,target)=>next=addresses[target],
            Jump(Some((reg,set)),target)=>{
                let cond=emit(&mut b,&mut n,if set {171} else {170},3,&[regs[reg],zero]);
                next=emit(&mut b,&mut n,169,2,&[cond,addresses[target],next]);
            }
            Write(dst,opcode,x,y)=>{
                let mut read=|a|match a {Reg(i)=>regs[i],Lit(v)=>constant(v,&mut n,&mut d)};
                let (a,c)=(read(x),read(y));
                let value=match opcode {
                    83=>a,
                    169=>{
                        let cond=emit(&mut b,&mut n,171,3,&[regs[SCC],zero]);
                        emit(&mut b,&mut n,169,2,&[cond,a,c])
                    }
                    170..=178=>{
                        let cond=emit(&mut b,&mut n,opcode,3,&[a,c]);
                        emit(&mut b,&mut n,169,2,&[cond,one,zero])
                    }
                    _=>emit(&mut b,&mut n,opcode,2,&[a,c]),
                };
                let mut enabled=run;
                if dst>=V {
                    let bit=emit(&mut b,&mut n,199,2,&[regs[EXEC],lane_bit]);
                    let active=emit(&mut b,&mut n,171,3,&[bit,zero]);
                    enabled=emit(&mut b,&mut n,167,3,&[run,active]);
                } else if matches!(opcode,128|130|197..=199) {
                    let flag=match opcode {
                        128=>emit(&mut b,&mut n,176,3,&[value,a]),
                        130=>emit(&mut b,&mut n,174,3,&[a,c]),
                        _=>emit(&mut b,&mut n,171,3,&[value,zero]),
                    };
                    let result=emit(&mut b,&mut n,169,2,&[flag,one,zero]);
                    regs[SCC]=emit(&mut b,&mut n,169,2,&[run,result,regs[SCC]]);
                }
                regs[dst]=emit(&mut b,&mut n,169,2,&[enabled,value,regs[dst]]);
            }
        }
        pc=emit(&mut b,&mut n,169,2,&[run,next,pc]);
    }
    op(&mut b,249,&[cont]);
    op(&mut b,248,&[cont]);
    let count=emit(&mut b,&mut n,128,2,&[pass,one]);
    let more=emit(&mut b,&mut n,176,3,&[count,limit]);
    let live=emit(&mut b,&mut n,171,3,&[pc,addresses[steps.len()]]);
    let again=emit(&mut b,&mut n,167,3,&[more,live]);
    op(&mut b,250,&[again,header,exit]);
    op(&mut b,248,&[exit]);
    b[patches[0]]=pc;
    b[patches[1]]=count;
    let values=regs.iter().enumerate().filter(|(i,_)|written[*i]).map(|(_,v)|*v);
    for (at,id) in patches[2..].iter().zip(values) {b[*at]=id;}
    let ptr=emit(&mut b,&mut n,65,8,&[13,zero,lane]); op(&mut b,62,&[ptr,regs[V]]);
    let mut w=vec![0x0723_0203,0x0001_0000,0,n,0];
    op(&mut w,17,&[1]);op(&mut w,14,&[0,1]);
    op(&mut w,15,&[5,15,0x6e69_616d,0,14]);op(&mut w,16,&[15,17,32,1,1]);
    op(&mut w,71,&[4,6,4]);op(&mut w,72,&[5,0,35,0]);op(&mut w,71,&[5,3]);
    op(&mut w,71,&[13,34,0]);op(&mut w,71,&[13,33,0]);op(&mut w,71,&[14,11,29]);
    op(&mut w,19,&[1]);op(&mut w,21,&[2,32,0]);op(&mut w,20,&[3]);w.extend(d);
    op(&mut w,28,&[4,2,length]);op(&mut w,30,&[5,4]);op(&mut w,32,&[7,2,5]);
    op(&mut w,32,&[8,2,2]);op(&mut w,32,&[9,1,2]);op(&mut w,33,&[10,1]);
    op(&mut w,59,&[7,13,2]);op(&mut w,59,&[9,14,1]);
    op(&mut w,54,&[1,15,0,10]);op(&mut w,248,&[16]);w.extend(b);op(&mut w,253,&[]);op(&mut w,56,&[]);
    Ok(w)
}

/// Triangular loop with crossing edges and complementary masks. The inner
/// trip count is copied from the current outer counter, not a literal.
pub fn dynamic_fixture() -> Vec<u8> {
    let mut code=loop_fixture();
    code.truncate(code.len()-4);
    let add=|k:u32| (0x25<<25)|(128+k);
    let tail=[
        0xbe82_0369, // s2 = s105
        0xbf06_8002, // s2 == 0
        0xbf85_0011, // jump to restore
        0xbe81_0302, // 0: outer: s1 = s2
        0xbe83_03ff, 0x5555_5555, // 1,2: even lanes
        0xbefe_0303, // 3: inner: EXEC = s3
        add(1),      // 4
        0x8903_c103, // 5: s3 ^= -1
        0x8081_8101, 0xbf07_8001, 0xbf85_fffa, // 6..8: --s1, back to 3
        0x8704_8102, // 9: s4 = s2 & 1
        0xbf85_0002, // 10: odd -> 13
        0xbf84_0002, // 11: even -> 14
        0x7e00_0280, // 12: poison
        add(3),      // 13
        0x8082_8102, 0xbf07_8002, 0xbf85_ffef, // 14..16: --s2, back to 0
        0xbefe_03c1, add(5), 0xbf81_0000,
    ];
    code.extend(tail.iter().flat_map(|w|w.to_le_bytes()));
    code
}

/// Synthetic scalar memory ABI: s[2:3] represents a single storage buffer
/// (not a raw host address). Offset 0 is input, offset 4 is output.
/// Only canonical non-coherent dword operations with null soffset and
/// initialized ordinary registers are accepted. No console address ABI.
pub fn translate_memory_compute(code:&[u8])->Result<Vec<u32>,ShaderError>{
    use crate::gfx10::{Fields,Operand,Cache};
    if code.is_empty()||code.len()>4096{return Err(unsupported());}
    let decoded=gfx10::decode(code)?;
    let mut offset=0;
    for i in &decoded{
        if i.offset!=offset{return Err(unsupported());}
        offset+=i.words.len()*4;
    }
    if offset!=code.len()||decoded.last().map(|i|i.words.as_slice())!=Some(&[0xBF81_0000][..]){
        return Err(unsupported());
    }
    let mut n=12u32;let mut decl=Vec::new();let mut body=Vec::new();
    fn constant(v:u32,n:&mut u32,d:&mut Vec<u32>)->u32{
        let id=*n;*n+=1;op(d,43,&[2,id,v]);id
    }
    fn emit(b:&mut Vec<u32>,n:&mut u32,opcode:u16,ty:u32,args:&[u32])->u32{
        let id=*n;*n+=1;let mut a=vec![ty,id];a.extend_from_slice(args);op(b,opcode,&a);id
    }
    let zero=constant(0,&mut n,&mut decl);let one=constant(1,&mut n,&mut decl);
    let mut reg=[None;106];let mut stored=false;
    for i in &decoded[..decoded.len()-1]{
        let name=i.name().ok_or_else(unsupported)?;
        if name=="s_nop"{continue;}
        match i.fields(false){
            Fields::Smem{data:Some(Operand::Scalar{code:dst,dwords:1}),base:Operand::Scalar{code:2,dwords:2},
                offset,soffset:Operand::Scalar{code:125,dwords:1},cache} if dst<106&&dst!=2&&dst!=3&&cache==Cache::default()=>{
                match(name,offset){
                    ("s_load_dword",0)=>{
                        let ptr=emit(&mut body,&mut n,65,5,&[6,zero]);
                        reg[dst as usize]=Some(emit(&mut body,&mut n,61,2,&[ptr]));
                    }
                    ("s_store_dword",4)=>{
                        let value=reg[dst as usize].ok_or_else(unsupported)?;
                        let ptr=emit(&mut body,&mut n,65,5,&[6,one]);op(&mut body,62,&[ptr,value]);stored=true;
                    }
                    _=>return Err(unsupported()),
                }
            }
            Fields::Sop{dst:Some(Operand::Scalar{code:dst,dwords:1}),src,imm:None} if dst<106&&dst!=2&&dst!=3=>{
                let mut args=Vec::new();
                for a in src{
                    args.push(match a{
                        Operand::Scalar{code,dwords:1} if code<106=>reg[code as usize].ok_or_else(unsupported)?,
                        Operand::Const(c @ 128..=192)=>constant(u32::from(c-128),&mut n,&mut decl),
                        Operand::Const(c @ 193..=208)=>constant(0u32.wrapping_sub(u32::from(c-192)),&mut n,&mut decl),
                        Operand::Literal(v)=>constant(v,&mut n,&mut decl),
                        _=>return Err(unsupported()),
                    });
                }
                reg[dst as usize]=Some(match(name,args.as_slice()){
                    ("s_mov_b32",[a])=>*a,
                    ("s_add_u32",[a,b])=>emit(&mut body,&mut n,128,2,&[*a,*b]),
                    ("s_sub_u32",[a,b])=>emit(&mut body,&mut n,130,2,&[*a,*b]),
                    _=>return Err(unsupported()),
                });
            }
            _=>return Err(unsupported()),
        }
    }
    if !stored{return Err(unsupported());}
    let mut w=vec![0x0723_0203,0x0001_0000,0,n,0];
    op(&mut w,17,&[1]);op(&mut w,14,&[0,1]);op(&mut w,15,&[5,8,0x6e69_616d,0]);op(&mut w,16,&[8,17,1,1,1]);
    op(&mut w,72,&[3,0,35,0]);op(&mut w,72,&[3,1,35,4]);op(&mut w,71,&[3,3]);op(&mut w,71,&[6,34,0]);op(&mut w,71,&[6,33,0]);
    op(&mut w,19,&[1]);op(&mut w,21,&[2,32,0]);op(&mut w,30,&[3,2,2]);op(&mut w,32,&[4,2,3]);op(&mut w,32,&[5,2,2]);op(&mut w,33,&[7,1]);
    w.extend(decl);op(&mut w,59,&[4,6,2]);op(&mut w,54,&[1,8,0,7]);op(&mut w,248,&[9]);w.extend(body);op(&mut w,253,&[]);op(&mut w,56,&[]);Ok(w)
}
/// s_load_dword s0, s[2:3], 0; s_add_u32 s0,s0,5;
/// s_store_dword s0,s[2:3],4; s_endpgm.
pub fn memory_fixture()->Vec<u8>{
    [0xf400_0001u32,0xfa00_0000,0x8000_8500,0xf440_0001,0xfa00_0004,0xbf81_0000]
        .iter().flat_map(|w|w.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forward_scc_branches_emit_structured_phi() {
        let code = vector_fixture();
        let decoded = gfx10::decode(&code).unwrap();
        assert_eq!(decoded.iter().filter(|i| i.name() == Some("s_cbranch_scc1")).count(), 2);
        let words = translate_vector_compute(&code).expect("structured branch fixture");
        let mut ops = Vec::new();
        let mut at = 5;
        while at < words.len() {
            let count = (words[at] >> 16) as usize;
            assert!(count > 0 && at + count <= words.len());
            ops.push(words[at] & 0xffff);
            at += count;
        }
        for opcode in [245, 247, 250] {
            assert_eq!(ops.iter().filter(|&&o| o == opcode).count(), 2, "opcode {opcode}");
        }
    }

    #[test]
    fn reject_unbounded_loop_but_accept_crossing_branches() {
        let bytes = |words: &[u32]| words.iter().flat_map(|w|w.to_le_bytes()).collect::<Vec<u8>>();
        // SCC comparison, backward conditional branch, reachable end.
        let loop_code = bytes(&[0xbf06_8585, 0xbf85_fffe, 0xbf81_0000]);
        assert_eq!(gfx10::decode(&loop_code).unwrap()[1].name(), Some("s_cbranch_scc1"));
        assert!(translate_vector_compute(&loop_code).is_err());
        let crossing = bytes(&[0xbf06_8585,0xbf85_0002,0xbf85_0002,0x7e00_0287,0x7e00_0287,0xbf81_0000]);
        assert!(translate_vector_compute(&crossing).is_ok());
        let bad=bytes(&[0xbf82_0001,0xbefe_03ff,0x5555_5555,0xbf81_0000]);
        assert!(translate_vector_compute(&bad).is_err());
    }

    #[test]
    fn nested_dynamic_and_exec_branches() {
        assert!(translate_dynamic_compute(&dynamic_fixture()).is_ok());
        let words=[0xbefe_0380u32,0xbf88_0001,0x7e00_0287,0xbf81_0000];
        let code:Vec<u8>=words.iter().flat_map(|w|w.to_le_bytes()).collect();
        assert!(translate_vector_compute(&code).is_ok());
        let cycle=[0xbf06_8069u32,0xbf85_ffff,0xbf81_0000];
        let bad:Vec<u8>=cycle.iter().flat_map(|w|w.to_le_bytes()).collect();
        assert!(translate_dynamic_compute(&bad).is_err());
    }

    #[test]
    fn bounded_loop_with_nested_exec_selection() {
        let mut code=loop_fixture();
        let words=translate_vector_compute(&code).unwrap();
        let mut at=5;
        let mut loops=0;
        while at<words.len() {
            if words[at]&0xffff==246 { loops+=1; }
            at+=(words[at]>>16) as usize;
        }
        assert_eq!(loops,1);
        let init=code.len()-15*4;
        for count in [1,64,0] {
            code[init]=128+count;
            assert_eq!(translate_vector_compute(&code).is_ok(),count!=0);
        }
        code[init]=131;
        code[init+4..init+8].copy_from_slice(&0xbe80_0383u32.to_le_bytes());
        assert!(translate_vector_compute(&code).is_err());
    }
    #[test]
    fn memory_fixture_lowers_and_rejects_out_of_bounds_offset(){
        let code=memory_fixture();
        let d=gfx10::decode(&code).unwrap();
        assert_eq!(d[0].name(),Some("s_load_dword"));
        assert_eq!(d[2].name(),Some("s_store_dword"));
        assert!(translate_memory_compute(&code).is_ok());
        let mut bad=code;bad[20]=8;
        assert!(translate_memory_compute(&bad).is_err());
    }
    #[test]
    fn synthetic_vector_mask_and_scc() {
        let code=vector_fixture();
        assert!(translate_vector_compute(&code).is_ok());
        let mut bad=code;bad.extend_from_slice(&[0;4]);
        assert!(translate_vector_compute(&bad).is_err());
    }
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
