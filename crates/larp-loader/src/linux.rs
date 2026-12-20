//! Non-executable PE staging for the native Linux backend.
//! Only the explicitly resolved slots are populated. No guest callbacks run here.
use crate::{ImportResolver, Resolution};
use anyhow::{Context, Result, bail, ensure};
use larp_pe::{ImageInfo, layout};
use std::ops::Range;

pub struct StagedImage {
    pub info: ImageInfo,
    pub missing: Vec<String>,
    pub base: u64,
    bytes: Vec<u8>,
    sections: Vec<Range<usize>>,
    functions: Vec<RuntimeFunction>,
}

impl StagedImage {
    pub fn stage(file: &[u8], base: Option<u64>, resolver: &impl ImportResolver) -> Result<Self> {
        let info = ImageInfo::parse(file)?;
        let size = info.size_of_image as usize;
        ensure!(
            (1..=512 * 1024 * 1024).contains(&size),
            "unsupported image size {size}"
        );
        let opt = layout::optional_header_offset(file).context("missing PE header")?;
        let headers = layout::read_u32(file, opt + 60).context("missing header size")? as usize;
        ensure!(
            headers >= opt + 112 && headers <= size && headers <= file.len(),
            "invalid header size"
        );
        let base = base.unwrap_or(info.image_base);
        ensure!(base.checked_add(size as u64).is_some(), "image VA overflow");
        let mut bytes = vec![0; size];
        bytes[..headers].copy_from_slice(&file[..headers]);
        let mut sections = Vec::<Range<usize>>::new();
        for section in &info.sections {
            let start = section.rva as usize;
            let raw = section.file_size as usize;
            let len = if section.virtual_size == 0 {
                raw
            } else {
                section.virtual_size as usize
            };
            if len == 0 {
                continue;
            }
            let end = start + len;
            ensure!(
                start >= headers
                    && end <= size
                    && !sections.iter().any(|s| start < s.end && end > s.start),
                "overlapping or invalid section"
            );
            if raw != 0 {
                let at = section.file_offset as usize;
                let src = file.get(at..at + raw).context("truncated section")?;
                let n = raw.min(len);
                bytes[start..start + n].copy_from_slice(&src[..n]);
            }
            sections.push(start..end);
        }
        let mut image = Self {
            info,
            missing: Vec::new(),
            base,
            bytes,
            sections,
            functions: Vec::new(),
        };
        if image.base != image.info.image_base {
            image.relocate(file)?;
            image.bytes[opt + 24..opt + 32].copy_from_slice(&base.to_le_bytes());
        }
        let mut slots = std::collections::BTreeSet::new();
        for module in image.info.imports.iter().chain(&image.info.delay_imports) {
            for entry in &module.entries {
                let slot = image.range(entry.iat_slot_rva as usize, 8)?;
                ensure!(
                    slot.start.is_multiple_of(8) && slots.insert(slot.start),
                    "unaligned or duplicate IAT slot"
                );
                let value = match resolver.resolve(&module.dll, &entry.symbol) {
                    Resolution::Found { address, .. } if address != 0 => address,
                    _ => {
                        image
                            .missing
                            .push(format!("{}!{}", module.dll, entry.symbol));
                        0
                    }
                };
                image.bytes[slot].copy_from_slice(&value.to_le_bytes());
            }
        }
        image.functions = image.parse_functions()?;
        Ok(image)
    }

    fn range(&self, start: usize, len: usize) -> Result<Range<usize>> {
        let end = start.checked_add(len).context("RVA overflow")?;
        ensure!(
            self.sections
                .iter()
                .any(|s| start >= s.start && end <= s.end),
            "unmapped RVA {start:#x}"
        );
        Ok(start..end)
    }

    pub fn read_word(&self, rva: usize) -> Result<u64> {
        let slot = self.range(rva, 8)?;
        Ok(u64::from_le_bytes(self.bytes[slot].try_into()?))
    }

    fn relocate(&mut self, file: &[u8]) -> Result<()> {
        let at = layout::data_directory_offset(file, layout::dir::BASERELOC)
            .context("missing relocations")?;
        let start = layout::read_u32(file, at).context("relocation RVA")? as usize;
        let len = layout::read_u32(file, at + 4).context("relocation size")? as usize;
        ensure!(
            len >= 8 && self.info.characteristics & layout::file_flags::RELOCS_STRIPPED == 0,
            "no relocations"
        );
        let directory = self.range(start, len)?;
        let mut cursor = start;
        let delta = self.base.wrapping_sub(self.info.image_base);
        while cursor < directory.end {
            let page = layout::read_u32(&self.bytes, cursor).context("relocation page")? as usize;
            let size =
                layout::read_u32(&self.bytes, cursor + 4).context("relocation block")? as usize;
            ensure!(
                size >= 8 && size.is_multiple_of(4) && size <= directory.end - cursor,
                "invalid relocation block"
            );
            for at in (cursor + 8..cursor + size).step_by(2) {
                let entry = layout::read_u16(&self.bytes, at).context("relocation entry")?;
                match entry >> 12 {
                    0 => continue,
                    10 => {
                        let rva = page + usize::from(entry & 4095);
                        let slot = self.range(rva, 8)?;
                        ensure!(
                            slot.end <= directory.start || slot.start >= directory.end,
                            "relocation touches directory"
                        );
                        let value = self.read_word(rva)?.wrapping_add(delta);
                        self.bytes[slot].copy_from_slice(&value.to_le_bytes());
                    }
                    kind => bail!("unsupported relocation {kind}"),
                }
            }
            cursor += size;
        }
        Ok(())
    }

    /// Fresh initialized TLS template for one thread. Callback invocation,
    /// Windows TLS indices and the guest TEB require a separate runtime.
    pub fn tls_template(&self) -> Result<Vec<u8>> {
        let Some(tls) = &self.info.tls else {
            return Ok(Vec::new());
        };
        let at = tls.directory_rva as usize;
        self.range(at, 40)?;
        let start = self.read_word(at)?;
        let end = self.read_word(at + 8)?;
        let zero = layout::read_u32(&self.bytes, at + 32).context("TLS zero fill")? as usize;
        let len = end.checked_sub(start).context("reversed TLS range")? as usize;
        ensure!(
            len <= 16 * 1024 * 1024 && zero <= 16 * 1024 * 1024 - len,
            "TLS too large"
        );
        let mut template = vec![0; len + zero];
        if len != 0 {
            let rva = start.checked_sub(self.base).context("TLS VA below base")? as usize;
            template[..len].copy_from_slice(&self.bytes[self.range(rva, len)?]);
        }
        Ok(template)
    }
}

mod interpreter;
pub use interpreter::Image;

mod modules;
pub use modules::{Modules, RuntimeFunction, read_image};
