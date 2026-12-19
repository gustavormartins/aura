use anyhow::{anyhow, bail, ensure, Context, Result};
use larp_hle::linux::Bindings;
use larp_loader::linux::Image;
use std::path::Path;

mod fixture;

fn probe() -> Result<()> {
    let result = larp_gpu::linux::compute_probe()?;
    println!("Vulkan GFX10 scalar readback: {result}");
    Ok(())
}

fn inspect(image: &Image) -> Result<Bindings> {
    let pe = &image.info;
    let bindings = Bindings::resolve(pe).map_err(anyhow::Error::msg)?;
    println!("AMD64 PE: {} sections, {} bytes, entry RVA {:#x}, TLS {}, relocations {}",
        pe.sections.len(),pe.size_of_image,pe.entry_rva,pe.tls.is_some(),pe.has_relocations);
    println!("{} imports, {} bound, {} missing, {} delayed modules",
        pe.import_count(),bindings.slots.len(),bindings.missing.len(),pe.delay_imports.len());
    for missing in bindings.missing.iter().take(32) {
        println!("Missing {missing:?}");
    }
    Ok(bindings)
}

fn interpret(image: &Image, bindings: &Bindings) -> Result<u64> {
    ensure!(bindings.missing.is_empty(), "unresolved imports; guest not started");
    image.interpret(|slot| {
        let service = bindings.slots.get(&slot).context("unbound IAT slot")?;
        service.invoke().map_err(|err| anyhow!("{service:?}: {err}"))
    })
}

pub fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    match (command.as_deref().and_then(|s|s.to_str()), args.next(), args.next()) {
        (Some("probe"),None,None) => probe(),
        (Some("self-test"),None,None) => {
            let image = Image::parse(&fixture::pe())?;
            let bindings = inspect(&image)?;
            let result = interpret(&image,&bindings)?;
            ensure!(result == 32, "bad readback {result}");
            println!("Synthetic PE64 -> HLE -> Vulkan -> return {result}: OK");
            Ok(())
        }
        (Some(mode @ ("inspect" | "preflight" | "interpret")),Some(path),None) => {
            let image = Image::open(Path::new(&path))?;
            let bindings = inspect(&image)?;
            match mode {
                "interpret" => println!("Interpreted return: {}", interpret(&image,&bindings)?),
                "preflight" => {
                    probe()?;
                    ensure!(bindings.missing.is_empty() && image.info.delay_imports.is_empty()
                        && image.info.tls.is_none(), "unsupported imports or TLS; launch blocked");
                    println!("Preflight only. No guest code executed. Instruction support unverified.");
                }
                _ => {}
            }
            Ok(())
        }
        _ => bail!("Linux: larp probe | self-test | inspect <exe> | preflight <exe> | interpret <exe>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_process_id_through_pe_import() -> Result<()> {
        let mut bytes = fixture::pe();
        bytes[0x360..0x380].fill(0);
        bytes[0x360..0x36c].copy_from_slice(b"kernel32.dll");
        bytes[0x382..0x395].copy_from_slice(b"GetCurrentProcessId");
        let image = Image::parse(&bytes)?;
        assert_eq!(interpret(&image,&inspect(&image)?)?, u64::from(std::process::id()));
        Ok(())
    }

    #[test]
    fn reject_missing_import_and_unknown_instruction() -> Result<()> {
        let mut bytes = fixture::pe();
        bytes[0x382] = b'X';
        let image = Image::parse(&bytes)?;
        assert!(interpret(&image,&inspect(&image)?).is_err());
        bytes[0x200] = 0xcc;
        let image = Image::parse(&bytes)?;
        assert!(image.interpret(|_| panic!("unexpected call")).is_err());
        Ok(())
    }

    #[test]
    fn reject_truncated_and_invalid_entry() {
        let mut bytes = fixture::pe();
        assert!(Image::parse(&bytes[..128]).is_err());
        bytes[0xa8..0xac].fill(0);
        assert!(Image::parse(&bytes).is_err());
    }
}
