use crate::compiler::Compiler;
use crate::config::FuzixConfig;
use crate::sdk::Registry;
use crate::toolchain::ToolchainManager;
use anyhow::{bail, Result};
use std::path::PathBuf;

pub fn execute(
    source: Option<PathBuf>,
    output: Option<PathBuf>,
    make_targets: Option<Vec<String>>,
    config: &FuzixConfig,
    toolchain: &ToolchainManager,
) -> Result<PathBuf> {
    let configured_platform = config.target.platform.as_deref();
    let emulator_platform = (config.target.emulator == "rcbus-6502" && config.target.cpu == "6502")
        .then_some("rcbus-6502");
    if let Some(platform) = configured_platform.or(emulator_platform) {
        let default_reference = if configured_platform.is_none() { "v0.4" }
            else if config.target.from_source { "master" } else { "latest" };
        let revision = config.target.fuzix.as_deref().unwrap_or(default_reference);
        let source = source.unwrap_or_else(|| PathBuf::from(&config.project.source));
        return Registry::new(toolchain)?.build(
            platform, revision, &source, output, make_targets, config.target.from_source,
            config.target.cpu_explicit.then_some(config.target.cpu.as_str()),
        );
    }
    if config.target.fuzix.is_some() || config.target.from_source {
        bail!("Select a board with --platform or [target].platform when selecting a FUZIX revision");
    }
    if !config.target.is_m68k() && !matches!(config.target.cpu.as_str(), "8080" | "z80") {
        bail!("No legacy compiler profile for CPU {}; select a board with --platform", config.target.cpu);
    }
    if make_targets.is_some() || !config.target.is_m68k() {
        toolchain.ensure_sdk()?;
    }
    let compiler = Compiler::new(config, toolchain);

    if let Some(targets) = make_targets {
        compiler.make(&targets)?;
        Ok(PathBuf::from(targets.first().cloned().unwrap_or_else(|| "app".to_string())))
    } else {
        let src = source.unwrap_or_else(|| PathBuf::from(&config.project.source));
        compiler.compile_source(src, output)
    }
}
