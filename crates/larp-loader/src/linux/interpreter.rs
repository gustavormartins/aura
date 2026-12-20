//! Linux PE64 staging and restricted, non-native interpreter.
use anyhow::{Context, Result, bail, ensure};
use iced_x86::{Code, Decoder, DecoderOptions, Register};
use larp_pe::ImageInfo;
use std::{fs::File, io::Read, path::Path};

const LIMIT: usize = 1024 * 1024 * 1024;

pub struct Image {
    pub info: ImageInfo,
    data: Vec<u8>,
    code: Vec<std::ops::Range<usize>>,
}

impl Image {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| path.display().to_string())?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= LIMIT as u64,
            "expected regular PE file <= 1 GiB"
        );
        let mut bytes = Vec::new();
        file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
        Self::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= LIMIT, "file exceeds 1 GiB");
        let info = ImageInfo::parse(bytes)?;
        ensure!(
            !info.is_dll() && info.entry_rva != 0,
            "expected an executable with an entry point"
        );
        let size = info.size_of_image as usize;
        ensure!(size <= LIMIT, "image exceeds 1 GiB");
        let mut sections: Vec<_> = info.sections.iter().collect();
        sections.sort_by_key(|s| s.rva);
        let mut end = 0;
        let mut code = Vec::new();
        let mut data = vec![0; size];
        for s in sections {
            let start = s.rva as usize;
            let raw = s.file_size as usize;
            let len = if s.virtual_size == 0 {
                raw
            } else {
                s.virtual_size as usize
            };
            ensure!(
                start >= end && start <= size && len <= size - start,
                "invalid or overlapping sections"
            );
            end = start + len;
            if raw == 0 {
                continue;
            }
            let from = s.file_offset as usize;
            let src = bytes
                .get(from..from.checked_add(raw).context("raw size overflow")?)
                .context("truncated PE section")?;
            let count = raw.min(len);
            data[start..start + count].copy_from_slice(&src[..count]);
            if s.characteristics & 0x2000_0000 != 0 {
                code.push(start..start + count);
            }
        }
        ensure!(
            code.iter().any(|r| r.contains(&(info.entry_rva as usize))),
            "entry outside file-backed code"
        );
        Ok(Self { info, data, code })
    }

    /// Only straight-line return values and indirect calls to registered
    /// no-argument imports are supported. Never jump to guest memory.
    pub fn interpret(&self, mut call: impl FnMut(u32) -> Result<u64>) -> Result<u64> {
        ensure!(
            self.info.tls.is_none() && self.info.delay_imports.is_empty(),
            "TLS and delay imports are not implemented"
        );
        let start = self.info.entry_rva as usize;
        let end = self
            .code
            .iter()
            .find(|r| r.contains(&start))
            .context("invalid entry")?
            .end;
        let mut decoder = Decoder::with_ip(
            64,
            &self.data[start..end],
            start as u64,
            DecoderOptions::NONE,
        );
        let mut result = None;
        for _ in 0..256 {
            ensure!(decoder.can_decode(), "entry truncated before return");
            let inst = decoder.decode();
            match inst.code() {
                Code::Mov_r32_imm32 if inst.op0_register() == Register::EAX => {
                    result = Some(u64::from(inst.immediate32()))
                }
                Code::Call_rm64
                    if inst.memory_base() == Register::RIP
                        && inst.segment_prefix() == Register::None =>
                {
                    result = Some(call(u32::try_from(inst.ip_rel_memory_address())?)?);
                }
                Code::Retnq => return result.context("return without initialized result"),
                _ => bail!(
                    "unsupported instruction {:?} at RVA {:#x}",
                    inst.code(),
                    inst.ip()
                ),
            }
        }
        bail!("interpreter instruction budget exceeded")
    }
}
