use crate::commands::build;
use crate::commands::disk;
use crate::commands::run;
use crate::config::FuzixConfig;
use crate::toolchain::ToolchainManager;
use anyhow::Result;
use colored::Colorize;
use std::path::PathBuf;

pub fn execute(
    source: Option<PathBuf>,
    args: Vec<String>,
    verbose: bool,
    emulator_override: Option<String>,
    config: &FuzixConfig,
    toolchain: &ToolchainManager,
) -> Result<u8> {
    if config.target.platform.is_some() || config.target.fuzix.is_some() {
        anyhow::bail!("fuzix test uses fixed emulator images. Use fuzix build for versioned SDKs");
    }
    let mut effective_config = config.clone();
    if let Some(emulator) = emulator_override {
        effective_config.target.emulator = emulator;
    }
    let config = &effective_config;
    if !config.target.supports_test() {
        anyhow::bail!("fuzix test requires 8080 or Z80 with cpmsim, or a Motorola 68k CPU with 68knano");
    }
    let src_path = source.unwrap_or_else(|| PathBuf::from(&config.project.source));
    let binary = build::execute(Some(src_path), None, None, config, toolchain)?;

    let binary_name = binary
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app");
    if !binary_name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)) {
        anyhow::bail!("The guest shell requires a program name containing only letters, digits, dots, underscores, or hyphens");
    }

    let fuzix_dest = format!("/bin/{}", binary_name);
    disk::execute_cp(binary, fuzix_dest.clone(), Some("755".to_string()), config, toolchain)?;

    println!(
        "{} Running test command inside FUZIX: {}",
        "==>".cyan().bold(),
        fuzix_dest.bold()
    );

    let status = run::execute(
        fuzix_dest,
        args,
        verbose,
        None,
        config,
        toolchain,
    )?;

    if status == 0 {
        println!("{} Test completed successfully", "✓".green().bold());
    } else {
        eprintln!("Test program exited with status {status}");
    }
    Ok(status)
}
