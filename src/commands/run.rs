use crate::config::FuzixConfig;
use crate::disk::DiskManager;
use crate::emulator::EmulatorRunner;
use crate::toolchain::ToolchainManager;
use anyhow::Result;

pub fn execute(
    command: String,
    args: Vec<String>,
    verbose: bool,
    emulator_override: Option<String>,
    config: &FuzixConfig,
    toolchain: &ToolchainManager,
) -> Result<u8> {
    let disk = DiskManager::new(config, toolchain);
    let runner = EmulatorRunner::new(config, toolchain, &disk);

    let mut full_command = command;
    for arg in args {
        full_command.push(' ');
        full_command.push_str(&quote_argument(&arg));
    }

    let (output, status) = runner.run_command(&full_command, verbose, emulator_override.as_deref())?;

    if !verbose && !output.is_empty() {
        print!("{output}");
    }

    Ok(status)
}

fn quote_argument(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', "'\\''"))
}
