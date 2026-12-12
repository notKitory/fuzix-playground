mod bundle;
mod commands;
mod compiler;
mod config;
mod disk;
mod emulator;
mod sdk;
mod toolchain;

use anyhow::Result;
use clap::{Parser, Subcommand};
use config::FuzixConfig;
use std::path::PathBuf;
use std::process::ExitCode;
use toolchain::ToolchainManager;

#[derive(Parser)]
#[command(
    name = "fuzix",
    author = "kitory",
    version = "0.2.0",
    about = "Modern native CLI developer tool and SDK for FUZIX OS"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Initialize a new FUZIX project in the current directory
    Init {
        /// Project name
        #[arg(short, long)]
        name: Option<String>,
        /// Target CPU (Z80 by default, or inferred from the emulator)
        #[arg(short, long)]
        cpu: Option<String>,
        /// Target emulator (e.g. cpmsim or 68knano)
        #[arg(short, long)]
        emulator: Option<String>,
    },

    /// Compile a C source file or run make
    Build {
        /// C source file to compile
        #[arg(value_name = "SOURCE.c")]
        source: Option<PathBuf>,
        /// Output binary path
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Run make targets instead
        #[arg(long, num_args = 0..)]
        make: Option<Vec<String>>,
        /// FUZIX board name from `fuzix targets`
        #[arg(long)]
        platform: Option<String>,
        /// FUZIX tag, full commit SHA, master or latest
        #[arg(long)]
        fuzix: Option<String>,
        /// Prepare the SDK locally from the exact upstream sources
        #[arg(long)]
        from_source: bool,
    },

    /// List boards and SDK availability for a revision of FUZIX
    Targets {
        /// FUZIX tag, full commit SHA or master
        #[arg(long)]
        fuzix: Option<String>,
    },

    /// Manage files on the FUZIX root disk image
    Disk {
        #[command(subcommand)]
        sub: DiskSubcommands,
    },

    /// Run a command inside the FUZIX emulator
    Run {
        /// Command to execute inside FUZIX
        command: String,
        /// Command arguments
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        /// Show full emulator startup log
        #[arg(short, long)]
        verbose: bool,
        /// Override emulator
        #[arg(short, long)]
        emulator: Option<String>,
    },

    /// Build, copy to disk, and run test in sequence
    Test {
        /// FUZIX board matching the boot image
        #[arg(long)]
        platform: Option<String>,
        /// FUZIX tag or commit matching the boot image
        #[arg(long)]
        fuzix: Option<String>,
        /// Prepare the SDK locally from the exact upstream sources
        #[arg(long)]
        from_source: bool,
        /// Source file to test
        #[arg(value_name = "SOURCE.c")]
        source: Option<PathBuf>,
        /// Program arguments
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        /// Show full emulator output
        #[arg(short, long)]
        verbose: bool,
        /// Override emulator
        #[arg(short, long)]
        emulator: Option<String>,
    },

    /// Open an interactive shell inside FUZIX
    Shell {
        /// Override emulator
        #[arg(short, long)]
        emulator: Option<String>,
    },

    /// List supported emulators and targets
    Emulators,
}

#[derive(Subcommand)]
enum DiskSubcommands {
    /// Copy a host file into the FUZIX root disk
    Cp {
        /// Local host file path
        src: PathBuf,
        /// Destination path on FUZIX disk (e.g. /bin/app)
        dest: String,
        /// Optional chmod mode (e.g. 755)
        #[arg(short, long)]
        mode: Option<String>,
    },
    /// List files on the FUZIX disk
    Ls {
        /// Target directory on FUZIX disk (default: /bin)
        path: Option<String>,
    },
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    let (_, mut config) = FuzixConfig::load_or_default(None)?;
    let toolchain = ToolchainManager::new(&config.emulators.repo, &config.emulators.release)?;

    match cli.command {
        Commands::Init { name, cpu, emulator } => {
            commands::init::execute(name, cpu, emulator)?;
        }
        Commands::Build { source, output, make, platform, fuzix, from_source } => {
            if platform.is_some() {
                config.target.platform = platform;
            }
            if fuzix.is_some() {
                config.target.fuzix = fuzix;
            }
            config.target.from_source = from_source;
            commands::build::execute(source, output, make, &config, &toolchain)?;
        }
        Commands::Targets { fuzix } => {
            let revision = fuzix.as_deref().or(config.target.fuzix.as_deref()).unwrap_or("master");
            sdk::Registry::new(&toolchain)?.list(revision)?;
        }
        Commands::Disk { sub } => match sub {
            DiskSubcommands::Cp { src, dest, mode } => {
                commands::disk::execute_cp(src, dest, mode, &config, &toolchain)?;
            }
            DiskSubcommands::Ls { path } => {
                commands::disk::execute_ls(path, &config, &toolchain)?;
            }
        },
        Commands::Run { command, args, verbose, emulator } => {
            if let Some(emulator) = emulator {
                config.target.select_emulator(emulator);
            }
            let status = commands::run::execute(command, args, verbose, &config, &toolchain)?;
            return Ok(ExitCode::from(status));
        }
        Commands::Test { source, args, verbose, emulator, platform, fuzix, from_source } => {
            let emulator = emulator.or_else(|| {
                platform.as_deref()
                    .filter(|&board| config.target.image_board() != Some(board))
                    .and_then(config::TargetConfig::emulator_for_board)
                    .map(str::to_owned)
            });
            if platform.is_some() {
                config.target.platform = platform;
            }
            if fuzix.is_some() {
                config.target.fuzix = fuzix;
            }
            config.target.from_source = from_source;
            let status = commands::test::execute(source, args, verbose, emulator, &config, &toolchain)?;
            return Ok(ExitCode::from(status));
        }
        Commands::Shell { emulator } => {
            if let Some(emulator) = emulator {
                config.target.select_emulator(emulator);
            }
            commands::shell::execute(&config, &toolchain)?;
        }
        Commands::Emulators => {
            commands::emulators::execute();
        }
    }

    Ok(ExitCode::SUCCESS)
}
