mod inspect;
mod interpreter;
mod probe;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use larp_hle::linux::LinuxResolver;
use larp_loader::linux::{Modules, StagedImage, read_image};
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "AURA native Linux PE preflight and synthetic Vulkan validation")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect a PE32+ image without executing it.
    Inspect {
        file: PathBuf,
        #[arg(long)]
        imports: bool,
        #[arg(long)]
        exports: bool,
    },
    /// Inspect a COFF import library.
    LibExports {
        file: PathBuf,
        #[arg(long)]
        list: bool,
    },
    /// Stage sections and report normal and delay imports. Never calls guest code.
    Preflight { file: PathBuf },
    /// List DLL dependencies and guest exports without executing them.
    Dependencies { directory: PathBuf },
    /// Exercise the built-in PE fixture and native driver. Supply a private cache path.
    Probe { cache: Option<PathBuf> },
    /// Run the synthetic scalar PE through the restricted interpreter.
    SelfTest,
    /// Evaluate the limited, non-native instruction subset.
    Interpret { file: PathBuf },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::LibExports { file, list } => inspect::lib_exports(&file, list),
        Command::SelfTest => interpreter::self_test(),
        Command::Interpret { file } => interpreter::run(&file),
        Command::Probe { cache: None } => {
            println!(
                "Vulkan GFX10 scalar readback: {}",
                larp_gpu::linux::compute_probe()?
            );
            Ok(())
        }
        Command::Probe { cache: Some(cache) } => probe::run(&cache),
        Command::Dependencies { directory } => {
            let mut libraries = Modules::default();
            let mut total_bytes = 0u64;
            for entry in std::fs::read_dir(directory)? {
                let entry = entry?;
                let path = entry.path();
                if !entry.file_type()?.is_file()
                    || !path
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("dll"))
                {
                    continue;
                }
                let image = StagedImage::stage(&read_image(&path)?, None, &LinuxResolver)?;
                total_bytes += u64::from(image.info.size_of_image);
                ensure!(total_bytes <= 1024 * 1024 * 1024, "library budget exceeded");
                libraries.load(&entry.file_name().to_string_lossy(), image)?;
            }
            for (name, image) in libraries.iter() {
                for module in image.info.imports.iter().chain(&image.info.delay_imports) {
                    for e in &module.entries {
                        let state = if image.read_word(e.iat_slot_rva as usize)? != 0 {
                            "HLE"
                        } else if libraries.lookup(&module.dll, &e.symbol)?.is_some() {
                            "export"
                        } else {
                            "missing"
                        };
                        println!(
                            "{name}\t{}\t{}\t{state}",
                            module.dll.to_ascii_lowercase(),
                            e.symbol
                        );
                    }
                }
            }
            Ok(())
        }
        Command::Preflight { file } => {
            let data = read_image(&file)?;
            let image = StagedImage::stage(&data, None, &LinuxResolver)?;
            let tls = image.tls_template()?;
            let info = &image.info;
            let mut total = 0;
            for (kind, modules) in [("import", &info.imports), ("delay", &info.delay_imports)] {
                for module in modules {
                    for entry in &module.entries {
                        let bound = image.read_word(entry.iat_slot_rva as usize)? != 0;
                        println!(
                            "{kind}\t{}\t{}\t{}",
                            module.dll,
                            entry.symbol,
                            if bound { "HLE" } else { "missing" }
                        );
                        total += 1;
                    }
                }
            }
            println!(
                "sections={} TLS_bytes={} callbacks={} unwind={} functions={} slots={} unresolved={}",
                info.sections.len(),
                tls.len(),
                info.tls.as_ref().map_or(0, |t| t.callback_rvas.len()),
                info.has_exception_table,
                image.functions().len(),
                total,
                image.missing.len()
            );
            ensure!(image.missing.is_empty(), "unresolved imports; staging only");
            Ok(())
        }
    }
}
