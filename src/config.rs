use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const CONFIG_FILE_NAME: &str = "fuzix.toml";
const DEFAULT_BOOT_IMAGE: &str = ".fuzix/images/boot.dsk";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FuzixConfig {
    pub project: ProjectConfig,
    #[serde(default)]
    pub target: TargetConfig,
    #[serde(default)]
    pub disk: DiskConfig,
    #[serde(default, alias = "toolchain")]
    pub emulators: EmulatorConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default = "default_source")]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "TargetOptions")]
pub struct TargetConfig {
    pub cpu: String,
    pub emulator: String,
    pub timeout: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fuzix: Option<String>,
    #[serde(skip)]
    pub from_source: bool,
    #[serde(skip)]
    pub cpu_explicit: bool,
}

#[derive(Deserialize)]
struct TargetOptions {
    cpu: Option<String>,
    emulator: Option<String>,
    platform: Option<String>,
    fuzix: Option<String>,
    #[serde(default = "default_timeout")]
    timeout: u64,
}

impl From<TargetOptions> for TargetConfig {
    fn from(options: TargetOptions) -> Self {
        let emulator = options.emulator.or_else(|| {
            options.platform.as_deref().and_then(Self::emulator_for_board).map(str::to_owned)
        });
        let mut target = Self::select(options.cpu, emulator);
        target.timeout = options.timeout;
        target.platform = options.platform;
        target.fuzix = options.fuzix;
        target
    }
}

impl TargetConfig {
    pub fn select(cpu: Option<String>, emulator: Option<String>) -> Self {
        let cpu_explicit = cpu.is_some();
        let cpu = cpu.unwrap_or_else(|| {
            match emulator.as_deref() {
                Some("68knano") => "68020",
                Some("v68" | "tiny68k" | "mini68k") => "68000",
                None | Some("cpmsim" | "rc2014" | "rcbus-z80" | "rcbus-z180") => "z80",
                Some("rcbus-6502") => "6502",
                _ => "8080",
            }
            .to_string()
        });
        let emulator = emulator.unwrap_or_else(|| {
            match cpu.as_str() {
                "68000" | "68010" | "68020" => "68knano",
                "6502" => "rcbus-6502",
                _ => "cpmsim",
            }
            .to_string()
        });
        Self {
            cpu, emulator, timeout: default_timeout(), platform: None, fuzix: None, from_source: false, cpu_explicit,
        }
    }

    pub fn select_emulator(&mut self, emulator: String) {
        if self.emulator == emulator {
            return;
        }
        self.emulator = emulator;
        if !self.supports_test() {
            self.cpu = Self::select(None, Some(self.emulator.clone())).cpu;
            self.cpu_explicit = false;
        }
    }

    pub fn image_board(&self) -> Option<&'static str> {
        match self.emulator.as_str() {
            "cpmsim" => Some("z80pack"),
            "68knano" => Some("68knano"),
            "tiny68k" => Some("tiny68k"),
            "mini68k" => Some("rbc-minim68k"),
            "rc2014" | "rcbus-z80" => Some("rc2014"),
            "rcbus-z180" => Some("rcbus-z180"),
            "rcbus-6502" => Some("rcbus-6502"),
            _ => None,
        }
    }

    pub fn emulator_for_board(board: &str) -> Option<&'static str> {
        match board {
            "z80pack" => Some("cpmsim"),
            "rbc-minim68k" => Some("mini68k"),
            "rc2014" => Some("rc2014"),
            "rcbus-z180" => Some("rcbus-z180"),
            "rcbus-6502" => Some("rcbus-6502"),
            "68knano" => Some("68knano"),
            "tiny68k" => Some("tiny68k"),
            _ => None,
        }
    }

    pub fn is_m68k(&self) -> bool {
        matches!(self.cpu.as_str(), "68000" | "68010" | "68020")
    }

    pub fn supports_test(&self) -> bool {
        match self.emulator.as_str() {
            "cpmsim" => matches!(self.cpu.as_str(), "8080" | "z80"),
            "rc2014" | "rcbus-z80" | "rcbus-z180" => self.cpu == "z80",
            "rcbus-6502" => self.cpu == "6502",
            "mini68k" => self.cpu == "68000",
            "68knano" | "tiny68k" => self.is_m68k(),
            _ => false,
        }
    }
}

impl Default for TargetConfig {
    fn default() -> Self {
        Self::select(None, None)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskConfig {
    #[serde(default = "default_boot_image")]
    pub boot_image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuzix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmulatorConfig {
    #[serde(default = "default_repo")]
    pub repo: String,
    #[serde(default = "default_release")]
    pub release: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rom: Option<String>,
}

fn default_version() -> String {
    "0.1.0".to_string()
}

fn default_source() -> String {
    "hello.c".to_string()
}

fn default_timeout() -> u64 {
    45
}

fn default_boot_image() -> String {
    DEFAULT_BOOT_IMAGE.to_string()
}

fn default_repo() -> String {
    "notKitory/fuzix-sh".to_string()
}

fn default_release() -> String {
    "latest".to_string()
}

impl DiskConfig {
    pub fn uses_custom_boot_image(&self) -> bool {
        self.boot_image != DEFAULT_BOOT_IMAGE
    }
}

impl Default for DiskConfig {
    fn default() -> Self {
        Self {
            boot_image: default_boot_image(),
            root_image: None,
            fuzix: None,
        }
    }
}

impl Default for EmulatorConfig {
    fn default() -> Self {
        Self {
            repo: default_repo(),
            release: default_release(),
            rom: None,
        }
    }
}

impl Default for FuzixConfig {
    fn default() -> Self {
        Self {
            project: ProjectConfig {
                name: "fuzix-app".to_string(),
                version: default_version(),
                source: default_source(),
            },
            target: TargetConfig::default(),
            disk: DiskConfig::default(),
            emulators: EmulatorConfig::default(),
        }
    }
}

impl FuzixConfig {
    /// Search for `fuzix.toml` in the given or current directory.
    pub fn find(start_dir: Option<&Path>) -> Result<Option<(PathBuf, Self)>> {
        let mut cur = match start_dir {
            Some(p) => p.to_path_buf(),
            None => std::env::current_dir().context("Failed to get current directory")?,
        };

        loop {
            let candidate = cur.join(CONFIG_FILE_NAME);
            if candidate.is_file() {
                let content = fs::read_to_string(&candidate)
                    .with_context(|| format!("Failed to read {}", candidate.display()))?;
                let config: FuzixConfig = toml::from_str(&content)
                    .with_context(|| format!("Failed to parse {}", candidate.display()))?;
                return Ok(Some((candidate, config)));
            }

            if !cur.pop() {
                break;
            }
        }

        Ok(None)
    }

    /// Load config from file or return default.
    pub fn load_or_default(start_dir: Option<&Path>) -> Result<(Option<PathBuf>, Self)> {
        Ok(match Self::find(start_dir)? {
            Some((path, config)) => (Some(path), config),
            None => (None, Self::default()),
        })
    }

    /// Save configuration to path.
    pub fn save<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        let content = toml::to_string_pretty(self)
            .context("Failed to serialize configuration to TOML")?;
        fs::write(path.as_ref(), content)
            .with_context(|| format!("Failed to write {}", path.as_ref().display()))?;
        Ok(())
    }
}
