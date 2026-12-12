use crate::commands::build;
use crate::commands::disk;
use crate::commands::run;
use crate::config::FuzixConfig;
use crate::disk::DiskManager;
use crate::sdk::Registry;
use crate::toolchain::ToolchainManager;
use anyhow::{bail, Context, Result};
use colored::Colorize;
use std::path::PathBuf;

const BUNDLED_IMAGE_REVISION: &str = "c637545f53d85be050af699dbfe03d5b899e1feb";

pub fn execute(
    source: Option<PathBuf>,
    args: Vec<String>,
    verbose: bool,
    emulator_override: Option<String>,
    config: &FuzixConfig,
    toolchain: &ToolchainManager,
) -> Result<u8> {
    let mut effective_config = config.clone();
    if let Some(emulator) = emulator_override {
        effective_config.target.select_emulator(emulator);
    }
    let config = &mut effective_config;
    if config.target.emulator == "v68" {
        anyhow::bail!("The Virtual68 disk boots FUZIX 0.1, which cannot run binaries from this SDK. Use fuzix run for programs already on that disk");
    }
    if !config.target.supports_test() {
        anyhow::bail!("fuzix test has no compatible SDK for {} with {}", config.target.emulator, config.target.cpu);
    }
    if config.target.platform.is_some() || config.target.fuzix.is_some()
        || config.target.from_source || config.disk.fuzix.is_some()
        || config.target.emulator == "rcbus-6502"
    {
        let board = config.target.image_board().context("No SDK board is mapped to this emulator")?;
        if let Some(selected) = &config.target.platform {
            if selected != board {
                bail!("The {} image is for {board}, but SDK board {selected} was selected", config.target.emulator);
            }
        }
        let registry = Registry::new(toolchain)?;
        let image_commit = if let Some(reference) = config.disk.fuzix.as_deref() {
            if matches!(reference, "master" | "latest") {
                bail!("Set [disk].fuzix to the tag or exact commit used to build the images");
            }
            DiskManager::new(config, toolchain).check_custom_images(&config.target.emulator)?;
            registry.resolve(reference, Some(board))?
        } else {
            if config.disk.root_image.is_some()
                || (config.target.emulator == "cpmsim" && config.disk.uses_custom_boot_image())
                || (config.target.emulator == "68knano" && config.emulators.rom.is_some())
            {
                bail!("Declare [disk].fuzix for your custom boot media before selecting a versioned SDK");
            }
            BUNDLED_IMAGE_REVISION.to_owned()
        };
        if let Some(reference) = config.target.fuzix.as_deref() {
            let commit = registry.resolve(reference, Some(board))?;
            if commit != image_commit {
                bail!("SDK FUZIX {commit} does not match the {} image at {image_commit}. Select a matching SDK or provide matching images with [disk].fuzix", config.target.emulator);
            }
        }
        config.target.platform = Some(board.to_owned());
        config.target.fuzix = Some(image_commit);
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
