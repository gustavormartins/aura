//! Read-only namespace. A resolved guest RVA is metadata, never a host
//! function pointer. No search in the host PATH or arbitrary directories.
use super::StagedImage;
use anyhow::{Context, Result, bail, ensure};
use larp_pe::{ImportSymbol, layout};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

pub fn read_image(p: &Path) -> Result<Vec<u8>> {
    const MAX: u64 = 512 * 1024 * 1024;
    let file = File::open(p).with_context(|| p.display().to_string())?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX,
        "expected a regular PE up to 512 MiB"
    );
    let mut data = Vec::new();
    file.take(MAX + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX, "file grew during staging");
    Ok(data)
}

#[derive(Default)]
pub struct Modules(BTreeMap<String, StagedImage>);
impl Modules {
    pub fn load(&mut self, name: &str, image: StagedImage) -> Result<()> {
        ensure!(
            image.info.is_dll()
                && name.to_ascii_lowercase().ends_with(".dll")
                && !name.contains(['/', '\\', ':']),
            "invalid library"
        );
        let key = name.to_ascii_lowercase();
        ensure!(!self.0.contains_key(&key), "duplicate library {key}");
        self.0.insert(key, image);
        Ok(())
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &StagedImage)> {
        self.0.iter()
    }

    /// Follow forwarders within this namespace only. A hint is not an ordinal.
    pub fn lookup(&self, dll: &str, symbol: &ImportSymbol) -> Result<Option<(&str, u32)>> {
        let mut dll = dll.to_ascii_lowercase();
        let mut symbol = symbol.clone();
        let mut seen = BTreeSet::new();
        for _ in 0..32 {
            if !dll.ends_with(".dll") {
                dll.push_str(".dll")
            }
            ensure!(
                seen.insert((dll.clone(), symbol.clone())),
                "export forwarder loop"
            );
            let Some((name, image)) = self.0.get_key_value(&dll) else {
                return Ok(None);
            };
            let Some(export) = image.info.exports.iter().find(|e| match &symbol {
                ImportSymbol::Name { name, .. } => e.name.as_ref() == Some(name),
                ImportSymbol::Ordinal(n) => e.ordinal == *n,
            }) else {
                return Ok(None);
            };
            if let Some(f) = &export.forward {
                let (module, target) = f.rsplit_once('.').context("malformed forwarder")?;
                dll = module.to_ascii_lowercase();
                symbol = if let Some(n) = target.strip_prefix('#') {
                    ImportSymbol::Ordinal(n.parse()?)
                } else {
                    ImportSymbol::Name {
                        hint: 0,
                        name: target.into(),
                    }
                };
                continue;
            }
            let Some(rva) = export.rva.filter(|&r| r != 0) else {
                return Ok(None);
            };
            image.range(rva as usize, 1)?;
            return Ok(Some((name, rva)));
        }
        bail!("too many forwarders")
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct RuntimeFunction {
    pub begin: u32,
    pub end: u32,
    pub unwind: u32,
}

impl StagedImage {
    pub(super) fn parse_functions(&self) -> Result<Vec<RuntimeFunction>> {
        if !self.info.has_exception_table {
            return Ok(Vec::new());
        }
        let at = layout::data_directory_offset(&self.bytes, layout::dir::EXCEPTION)
            .context("missing exception directory")?;
        let read = |at| layout::read_u32(&self.bytes, at).context("truncated exception directory");
        let start = read(at)? as usize;
        let n = read(at + 4)? as usize;
        ensure!(
            n.is_multiple_of(12) && n <= 12 * 1_000_000,
            "invalid exception table size"
        );
        let mut funcs = Vec::with_capacity(n / 12);
        let mut previous = 0;
        for at in self.range(start, n)?.step_by(12) {
            let (begin, end, unwind) = (read(at)?, read(at + 4)?, read(at + 8)?);
            ensure!(begin >= previous && begin < end, "invalid function range");
            self.range(begin as usize, (end - begin) as usize)?;
            self.range(unwind as usize, 4)?;
            funcs.push(RuntimeFunction { begin, end, unwind });
            previous = end;
        }
        Ok(funcs)
    }
    pub fn functions(&self) -> &[RuntimeFunction] {
        &self.functions
    }
    pub fn function_at(&self, pc: u64) -> Option<&RuntimeFunction> {
        let rva = u32::try_from(pc.checked_sub(self.base)?).ok()?;
        let i = self
            .functions
            .partition_point(|f| f.begin <= rva)
            .checked_sub(1)?;
        self.functions.get(i).filter(|f| rva < f.end)
    }
    /// Compute caller RIP/RSP in a captured stack after a completed prologue.
    /// Supports leaf frames, PUSH_NONVOL, ALLOC_SMALL and ALLOC_LARGE.
    /// Caller must exclude epilogues. Reject handlers, frame registers and
    /// other unwind operations rather than estimating the stack size.
    pub fn unwind_body(&self, pc: u64, stack: &[u8]) -> Result<(u64, usize)> {
        let rva = pc.checked_sub(self.base).context("below base")?;
        ensure!(
            self.info
                .sections
                .iter()
                .any(|s| s.characteristics & 0x2000_0000 != 0
                    && rva >= s.rva as u64
                    && rva - (s.rva as u64) < u64::from(s.virtual_size.max(s.file_size))),
            "pc outside code"
        );
        let mut skip = 0usize;
        if let Some(func) = self.function_at(pc) {
            let at = func.unwind as usize;
            let h = &self.bytes[self.range(at, 4)?];
            ensure!(
                h[0] == 1 && h[3] == 0 && rva >= func.begin as u64 + h[1] as u64,
                "unsupported unwind header or prologue"
            );
            let data = &self.bytes[self.range(at + 4, h[2] as usize * 2)?];
            let mut codes = data.chunks_exact(2);
            let slot = |v: &[u8]| u16::from_le_bytes([v[0], v[1]]) as usize;
            while let Some(code) = codes.next() {
                let arg = code[1] >> 4;
                let size = match (code[1] & 15, arg) {
                    (0, _) => 8,
                    (2, n) => usize::from(n) * 8 + 8,
                    (1, 0) => slot(codes.next().context("missing allocation")?) * 8,
                    (1, 1) => {
                        slot(codes.next().context("missing low word")?)
                            | (slot(codes.next().context("missing high word")?) << 16)
                    }
                    _ => bail!("unsupported unwind operation"),
                };
                skip = skip.checked_add(size).context("stack offset overflow")?;
            }
        }
        let caller = u64::from_le_bytes(
            stack
                .get(skip..skip + 8)
                .context("truncated stack")?
                .try_into()?,
        );
        Ok((caller, skip + 8))
    }
}
