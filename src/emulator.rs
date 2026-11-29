use crate::config::FuzixConfig;
use crate::disk::DiskManager;
use crate::toolchain::ToolchainManager;
use anyhow::{bail, Context, Result};
use colored::Colorize;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::{env, fs};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct EmulatorRunner<'a> {
    pub config: &'a FuzixConfig,
    pub toolchain: &'a ToolchainManager,
    pub disk: &'a DiskManager<'a>,
}

impl<'a> EmulatorRunner<'a> {
    pub fn new(config: &'a FuzixConfig, toolchain: &'a ToolchainManager, disk: &'a DiskManager<'a>) -> Self {
        Self { config, toolchain, disk }
    }

    fn prepare_emulator_working_dir(&self, emulator: &str, package: &Path) -> Result<PathBuf> {
        let work_dir = PathBuf::from(".fuzix").join("emulator_work").join(emulator);
        fs::create_dir_all(&work_dir)?;

        self.disk.ensure_images(emulator, Some(package))?;
        let root = fs::canonicalize(self.disk.root_image_path(emulator))?;

        if emulator == "68knano" {
            let rom_path = package.join("68knano.rom");
            fs::copy(&rom_path, work_dir.join("68knano.rom"))
                .with_context(|| format!("Could not load ROM: {}", rom_path.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let ide_path = work_dir.join("68knano.ide");
                let _ = fs::remove_file(&ide_path);
                symlink(&root, &ide_path)?;
            }
        } else if emulator == "v68" || emulator == "tiny68k" {
            let boot_dat = package.join("boot.dat");
            if boot_dat.exists() {
                fs::copy(&boot_dat, work_dir.join("boot.dat"))?;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let disk_img = work_dir.join("disk.img");
                let drive_ide = work_dir.join("drive.ide");
                let _ = fs::remove_file(&disk_img);
                let _ = fs::remove_file(&drive_ide);
                symlink(&root, &disk_img)?;
                symlink(&root, &drive_ide)?;
            }
        } else if emulator == "cpmsim" {
            let disks_dir = work_dir.join("disks");
            fs::create_dir_all(&disks_dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let boot = fs::canonicalize(self.disk.boot_image_path())?;
                let _ = fs::remove_file(disks_dir.join("drivea.dsk"));
                let _ = fs::remove_file(disks_dir.join("drivei.dsk"));
                symlink(&boot, disks_dir.join("drivea.dsk"))?;
                symlink(&root, disks_dir.join("drivei.dsk"))?;
            }
        }

        Ok(work_dir)
    }

    fn build_command(&self, emulator: &str, package: &Path, work_dir: &Path) -> Result<CommandBuilder> {
        let mut cmd = CommandBuilder::new(package.join(emulator));
        cmd.cwd(work_dir);

        if emulator == "cpmsim" {
            let tools = package.join("srctools");
            let path = env::var_os("PATH").unwrap_or_default();
            cmd.env("PATH", env::join_paths(std::iter::once(tools).chain(env::split_paths(&path)))?);
        }

        if emulator == "68knano" {
            cmd.arg("-f");
            if let Some(c) = self.config.target.cpu.strip_prefix("680") {
                match c {
                    "10" => { cmd.arg("-1"); }
                    "20" => { cmd.arg("-2"); }
                    _ => { cmd.arg("-0"); }
                }
            }
            if work_dir.join("68knano.rom").exists() {
                cmd.arg("-r");
                cmd.arg("68knano.rom");
            }
            if work_dir.join("68knano.ide").exists() {
                cmd.arg("-i");
                cmd.arg("68knano.ide");
            }
        }

        Ok(cmd)
    }

    /// Run an interactive shell in the emulator.
    pub fn shell(&self, emulator_override: Option<&str>) -> Result<()> {
        let emu_name = emulator_override.unwrap_or(&self.config.target.emulator);
        let package = self.toolchain.ensure_emulator(emu_name)?;
        let work_dir = self.prepare_emulator_working_dir(emu_name, &package)?;

        println!(
            "{} Starting interactive session on {} (Press Ctrl-] or type 'shutdown' to exit)",
            "==>".bright_green().bold(),
            emu_name.bold()
        );

        let pty_system = native_pty_system();
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        let pair = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let cmd = self.build_command(emu_name, &package, &work_dir)?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;

        enable_raw_mode()?;
        struct RawModeGuard;
        impl Drop for RawModeGuard {
            fn drop(&mut self) {
                let _ = disable_raw_mode();
            }
        }
        let guard = RawModeGuard;
        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);

        let mut killer = child.clone_killer();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 128];
            while let Ok(n) = stdin.read(&mut buf) {
                if n == 0 || buf[..n].contains(&0x1D) || writer.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            let _ = killer.kill();
        });

        let mut stdout = std::io::stdout();
        let mut tail = String::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || stdout.write_all(&buf[..n]).and_then(|_| stdout.flush()).is_err() {
                break;
            }
            tail.push_str(&String::from_utf8_lossy(&buf[..n]));
            if halted(&tail) {
                break;
            }
            let keep_from = tail.char_indices().rev().nth(32).map_or(0, |(index, _)| index);
            tail.drain(..keep_from);
        }

        let _ = child.kill();
        let _ = child.wait();
        drop(guard);
        println!("\r\n{} Emulator session closed.", "✓".green());
        Ok(())
    }

    /// Run a command in the emulator non-interactively and capture output and status.
    pub fn run_command(
        &self,
        command_line: &str,
        verbose: bool,
        emulator_override: Option<&str>,
    ) -> Result<(String, u8)> {
        let emulator = emulator_override.unwrap_or(&self.config.target.emulator);
        if command_line.chars().any(char::is_control) {
            bail!("Guest commands must fit on a single terminal line");
        }

        let package = self.toolchain.ensure_emulator(emulator)?;
        let work_dir = self.prepare_emulator_working_dir(emulator, &package)?;
        let pair = native_pty_system().openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let mut child = pair.slave.spawn_command(self.build_command(emulator, &package, &work_dir)?)?;
        drop(pair.slave);

        let (sender, receiver) = mpsc::sync_channel(16);
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || sender.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let result = (|| {
            const STATUS_MARKER: &str = "__FUZIX_EXIT__";
            let script = format!("( {command_line} ); fuzix_status=$?; echo; echo {STATUS_MARKER}$fuzix_status");
            let start = Instant::now();
            let timeout = Duration::from_secs(self.config.target.timeout);
            let mut pending = String::new();
            let mut output = String::new();
            let mut command_sent = false;
            let mut status = None;

            loop {
                let elapsed = start.elapsed();
                let event = if elapsed < timeout {
                    receiver.recv_timeout(timeout - elapsed)
                } else {
                    Err(mpsc::RecvTimeoutError::Timeout)
                };
                let bytes = match event {
                    Ok(bytes) => bytes,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let stage = if status.is_some() { "shutdown" } else if command_sent { "command completion" } else { "login prompt" };
                        bail!("Timeout waiting for emulator {stage}");
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        let status = status.context("Emulator exited before the guest command returned")?;
                        return Ok((output, status));
                    }
                };
                let chunk = String::from_utf8_lossy(&bytes);
                if verbose {
                    print!("{chunk}");
                    std::io::stdout().flush()?;
                }
                pending.push_str(&chunk.replace('\r', ""));

                if !command_sent {
                    let prompt = pending.trim_end();
                    let response: &[u8] = if prompt.ends_with("bootdev:") {
                        match emulator {
                            "68knano" => b"1\r",
                            "v68" => b"2\r",
                            _ => b"0\r",
                        }
                    } else if prompt.ends_with("Continue?") {
                        b"no\r"
                    } else if prompt.ends_with("login:") {
                        b"root\r"
                    } else if prompt.ends_with("boot:") || prompt.ends_with("Boot>") || (emulator == "v68" && prompt.ends_with('>')) {
                        b"b\r"
                    } else if pending.ends_with("# ") || pending.ends_with("$ ") {
                        writer.write_all(script.as_bytes())?;
                        command_sent = true;
                        b"\r"
                    } else {
                        continue;
                    };
                    writer.write_all(response)?;
                    pending.clear();
                } else if let Some(code) = status {
                    if halted(&pending) {
                        return Ok((output, code));
                    }
                } else {
                    while let Some(end) = pending.find('\n') {
                        let line = &pending[..end];
                        if let Some(code) = line.strip_prefix(STATUS_MARKER).and_then(|code| code.trim().parse::<u8>().ok()) {
                            status = Some(code);
                            if output.ends_with('\n') {
                                output.pop(); // Remove the separator emitted before the status.
                            }
                            writer.write_all(b"shutdown\r")?;
                            pending.drain(..=end);
                            break;
                        }
                        if line != script {
                            output.push_str(line);
                            output.push('\n');
                        }
                        pending.drain(..=end);
                    }
                }
            }
        })();

        let _ = child.kill();
        let _ = child.wait();
        result
    }
}

fn halted(output: &str) -> bool {
    output.lines().any(|line| {
        let line = line.trim();
        let line = line.strip_prefix("# ").or_else(|| line.strip_prefix("$ ")).unwrap_or(line);
        matches!(line, "Halted." | "System halted" | "System halted.")
    })
}
