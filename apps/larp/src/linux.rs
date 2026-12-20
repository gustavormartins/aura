mod inspect;
mod interpreter;
mod probe;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use larp_hle::linux::LinuxResolver;
use larp_loader::linux::StagedImage;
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
        Command::Preflight { file } => {
            let data =
                std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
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
                "sections={} TLS_bytes={} callbacks={} unwind={} slots={} unresolved={}",
                info.sections.len(),
                tls.len(),
                info.tls.as_ref().map_or(0, |t| t.callback_rvas.len()),
                info.has_exception_table,
                total,
                image.missing.len()
            );
            ensure!(image.missing.is_empty(), "unresolved imports; staging only");
            Ok(())
        }
    }
}
