use crate::config::FuzixConfig;
use crate::toolchain::ToolchainManager;
use anyhow::{bail, Context, Result};
use colored::Colorize;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct DiskManager<'a> {
    pub config: &'a FuzixConfig,
    pub toolchain: &'a ToolchainManager,
}

impl<'a> DiskManager<'a> {
    pub fn new(config: &'a FuzixConfig, toolchain: &'a ToolchainManager) -> Self {
        Self { config, toolchain }
    }

    pub fn boot_image_path(&self) -> PathBuf {
        PathBuf::from(&self.config.disk.boot_image)
    }

    pub fn root_image_path(&self, emulator: &str) -> PathBuf {
        if let Some(image) = &self.config.disk.root_image {
            return PathBuf::from(image);
        }
        let default = match emulator {
            "cpmsim" => ".fuzix/images/cpmsim-root.dsk",
            "v68" => ".fuzix/images/v68-root.dsk",
            "tiny68k" => ".fuzix/images/tiny68k-root.dsk",
            "rc2014" | "rcbus-z80" | "rcbus-z180" | "rcbus-6502" | "mini68k" => {
                return PathBuf::from(".fuzix/images").join(format!("{emulator}-root.dsk"));
            }
            _ => ".fuzix/images/hd-fuzix.dsk",
        };
        PathBuf::from(default)
    }

    /// Create project images from the SDK or the selected emulator package.
    pub fn ensure_images(&self, emulator: &str, package: Option<&Path>) -> Result<()> {
        if self.config.disk.fuzix.is_some() {
            return self.check_custom_images(emulator);
        }
        let boot = self.boot_image_path();
        let root = self.root_image_path(emulator);

        if emulator == "cpmsim" || package.is_none() {
            if !boot.is_file() || !root.is_file() {
                self.toolchain.ensure_sdk()?;
                let images = self.toolchain.runtime_dir().join("images");
                copy_missing_image(&images.join("boot.dsk"), &boot)?;
                copy_missing_image(&images.join("hd-fuzix.dsk"), &root)?;
            }
        } else if !root.is_file() {
            let package = package.context("No emulator package was provided for the disk image")?;
            copy_missing_image(&package.join("disk.img"), &root)?;
        }
        Ok(())
    }

    pub(crate) fn check_custom_images(&self, emulator: &str) -> Result<()> {
        let root = self.config.disk.root_image.as_deref().context("Set [disk].root_image when declaring [disk].fuzix")?;
        if !Path::new(root).is_file() {
            bail!("The configured FUZIX root image does not exist: {root}");
        }
        if emulator == "cpmsim" && !self.boot_image_path().is_file() {
            bail!("A boot image for the selected FUZIX revision is required at {}", self.boot_image_path().display());
        }
        if matches!(emulator, "68knano" | "mini68k") && self.config.emulators.rom.is_none() {
            bail!("Set [emulators].rom to the boot ROM required by {emulator}");
        }
        if let Some(rom) = &self.config.emulators.rom {
            if emulator != "cpmsim" && !Path::new(rom).is_file() {
                bail!("The configured ROM file does not exist: {rom}");
            }
        }
        Ok(())
    }

    /// Copy a host file onto the FUZIX disk image at the target path.
    pub fn copy_file<P: AsRef<Path>>(&self, src: P, dest_fuzix_path: &str, mode: Option<&str>) -> Result<()> {
        let src_path = src.as_ref();
        if !src_path.is_file() {
            bail!("Host file not found: {}", src_path.display());
        }
        let root_img = self.ucp_image()?;
        let src_file_name = src_path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid source filename")?;

        let (dest_dir, dest_file_name) = if dest_fuzix_path.ends_with('/') {
            (dest_fuzix_path.trim_end_matches('/'), src_file_name)
        } else {
            let p = Path::new(dest_fuzix_path);
            let dir = p.parent().and_then(|p| p.to_str()).unwrap_or("/");
            let name = p.file_name().and_then(|p| p.to_str()).unwrap_or(src_file_name);
            (dir, name)
        };

        let dest_dir = if dest_dir.is_empty() { "/" } else { dest_dir };
        // ucp uses whitespace-delimited tokens and a fixed-size destination buffer.
        validate_ucp_token(dest_dir, 110)?;
        validate_ucp_token(src_file_name, 100)?;
        validate_ucp_token(dest_file_name, 14)?;
        if let Some(mode) = mode {
            if mode.is_empty() || mode.len() > 4 || !mode.bytes().all(|byte| (b'0'..=b'7').contains(&byte)) {
                bail!("Invalid octal mode: {mode}");
            }
        }

        println!(
            "{} Copying {} -> {} on FUZIX disk",
            "==>".cyan().bold(),
            src_path.display().to_string().bold(),
            format!("{}/{}", dest_dir, dest_file_name).bold()
        );

        let parent_dir = src_path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        self.run_ucp(&root_img, parent_dir, &format!("cd {dest_dir}\n"))?;
        self.run_ucp(&root_img, parent_dir, &format!("cd {dest_dir}\nbget {src_file_name} {dest_file_name}\n"))?;
        if let Some(mode) = mode {
            self.run_ucp(&root_img, parent_dir, &format!("cd {dest_dir}\nchmod {mode} {dest_file_name}\n"))?;
        }

        println!("{} Injected file into disk successfully", "✓".green().bold());
        Ok(())
    }

    pub fn list_dir(&self, fuzix_path: &str) -> Result<()> {
        validate_ucp_token(fuzix_path, 110)?;
        let root_img = self.ucp_image()?;
        let output = self.run_ucp(&root_img, Path::new("."), &format!("ls {fuzix_path}\n"))?;
        print!("{output}");
        Ok(())
    }

    fn ucp_image(&self) -> Result<PathBuf> {
        let emulator = &self.config.target.emulator;
        if self.config.disk.fuzix.is_some() {
            self.check_custom_images(emulator)?;
        }
        self.toolchain.ensure_sdk()?;
        let root = self.root_image_path(emulator);
        let partition = ide_root_device(emulator);
        if !root.is_file() {
            let package = partition.map(|_| self.toolchain.ensure_emulator(emulator)).transpose()?;
            self.ensure_images(emulator, package.as_deref())?;
        }
        let root = fs::canonicalize(root)?;
        if let Some(partition) = partition {
            return ide_root_partition(root, partition, emulator == "tiny68k");
        }
        Ok(root)
    }

    fn run_ucp(&self, image: &Path, cwd: &Path, script: &str) -> Result<String> {
        let ucp = self.toolchain.ucp_binary();
        let mut command = Command::new(&ucp);
        if self.config.target.emulator == "tiny68k" {
            command.arg("-b");
        }
        let mut child = command.arg(image)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("Failed to run ucp: {}", ucp.display()))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(script.as_bytes())?;
        }

        let output = child.wait_with_output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !output.status.success() || !stderr.is_empty() || stdout.lines().any(|line| line.starts_with("cd: error")) {
            bail!("ucp command failed ({}): {}", output.status, format!("{stdout}{stderr}").trim());
        }
        Ok(stdout.into_owned())
    }
}

pub(crate) fn ide_root_device(emulator: &str) -> Option<u8> {
    match emulator {
        "68knano" | "tiny68k" | "rc2014" | "rcbus-z80" | "rcbus-z180" | "rcbus-6502" => Some(1),
        "v68" | "mini68k" => Some(2),
        _ => None,
    }
}

fn ide_root_partition(image: PathBuf, partition: u8, swapped: bool) -> Result<PathBuf> {
    const SECTOR_SIZE: u64 = 512;
    let mut disk = fs::File::open(&image)?;
    let mut mbr = [0; SECTOR_SIZE as usize];
    disk.read_exact(&mut mbr)?;
    let mut ide_header_size = 0;
    if mbr.starts_with(b"1DED15C0") {
        disk.read_exact(&mut mbr)?;
        disk.read_exact(&mut mbr)?;
        ide_header_size = 2 * SECTOR_SIZE;
    }
    if swapped {
        for word in mbr.chunks_exact_mut(2) {
            word.swap(0, 1);
        }
    }
    // ucp adds the virtual IDE header offset itself.
    let entry = 446 + (usize::from(partition) - 1) * 16;
    let start = u64::from(u32::from_le_bytes(mbr[entry + 8..entry + 12].try_into()?));
    let sectors = u64::from(u32::from_le_bytes(mbr[entry + 12..entry + 16].try_into()?));
    let partition_end = ide_header_size + (start + sectors) * SECTOR_SIZE;
    if mbr[510..] != [0x55, 0xAA] || mbr[entry + 4] == 0 || start == 0 || sectors == 0
        || partition_end > disk.metadata()?.len()
    {
        bail!("Invalid IDE root partition {partition} in {}", image.display());
    }
    if partition_end > i32::MAX as u64 {
        bail!("IDE root partition exceeds ucp's offset limit");
    }
    let offset = start * SECTOR_SIZE;
    let mut image = image.into_os_string();
    image.push(format!(":{offset}"));
    Ok(PathBuf::from(image))
}

fn validate_ucp_token(token: &str, max_len: usize) -> Result<()> {
    if token.is_empty() || token.len() > max_len || token.chars().any(|c| c.is_whitespace() || c.is_control() || c == ';') {
        bail!("Invalid ucp path component: {token:?}");
    }
    Ok(())
}

fn copy_missing_image(from: &Path, to: &Path) -> Result<()> {
    if !to.exists() {
        if let Some(parent) = to.parent().filter(|path| !path.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        fs::copy(from, to).with_context(|| format!("Could not create disk image {} from {}", to.display(), from.display()))?;
    }
    if !to.is_file() {
        bail!("Disk image path is not a file: {}", to.display());
    }
    Ok(())
}
