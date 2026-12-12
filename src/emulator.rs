use crate::config::FuzixConfig;
use crate::disk::{ide_root_device, DiskManager};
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

        if emulator == "v68" {
            fs::copy(package.join("boot.dat"), work_dir.join("boot.dat"))?;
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
        } else if emulator == "mini68k" {
            let file = self.config.emulators.rom.as_deref()
                .context("Set [emulators].rom to the Mini68K BIOS 10.3 file")?;
            let mut rom = fs::read(file).with_context(|| format!("Could not read the Mini68K BIOS at {file}"))?;
            if !matches!(rom.len(), 49_152 | 131_072) {
                bail!("Mini68K requires a 48 KiB BIOS or a 128 KiB ROM");
            }
            rom.resize(131_072, 0xff);
            fs::write(work_dir.join("boot.rom"), rom)?;
        }

        Ok(work_dir)
    }

    fn build_command(&self, emulator: &str, package: &Path, work_dir: &Path) -> Result<CommandBuilder> {
        // EmulatorKit selects a board from argv[0] unless the binary is named rc2014.
        let executable = if emulator == "rcbus-z80" { "rc2014" } else { emulator };
        let mut cmd = CommandBuilder::new(package.join(executable));
        cmd.cwd(work_dir);

        if emulator == "cpmsim" {
            let tools = package.join("srctools");
            let path = env::var_os("PATH").unwrap_or_default();
            cmd.env("PATH", env::join_paths(std::iter::once(tools).chain(env::split_paths(&path)))?);
        }

        if emulator == "68knano" || emulator == "tiny68k" {
            cmd.arg("-f");
            if let Some(c) = self.config.target.cpu.strip_prefix("680") {
                match c {
                    "10" => { cmd.arg("-1"); }
                    "20" => { cmd.arg("-2"); }
                    _ => { cmd.arg("-0"); }
                }
            }
            cmd.arg("-r");
            cmd.arg(self.config.emulators.rom.as_ref().map(PathBuf::from)
                .map(fs::canonicalize).transpose()?
                .unwrap_or_else(|| package.join(format!("{emulator}.rom"))));
            cmd.arg("-i");
            cmd.arg(fs::canonicalize(self.disk.root_image_path(emulator))?);
        }

        let board_args: &[&str] = match emulator {
            "rc2014" => &["-f", "-m", "easyz80", "-R"],
            "rcbus-z80" => &["-f", "-b", "-k", "-R"],
            "rcbus-z180" => &["-f", "-m", "sc126"],
            "rcbus-6502" => &["-f", "-1"],
            "mini68k" => &["-0", "-f"],
            _ => &[],
        };
        if !board_args.is_empty() {
            cmd.args(board_args);
            cmd.arg("-r");
            if emulator == "mini68k" {
                cmd.arg("boot.rom");
            } else if let Some(rom) = &self.config.emulators.rom {
                cmd.arg(fs::canonicalize(rom)?);
            } else {
                cmd.arg(package.join("boot.rom"));
            }
            cmd.arg("-i");
            cmd.arg(fs::canonicalize(self.disk.root_image_path(emulator))?);
        }

        Ok(cmd)
    }

    /// Run an interactive shell in the emulator.
    pub fn shell(&self) -> Result<()> {
        let emu_name = &self.config.target.emulator;
        let package = self.toolchain.ensure_emulator(emu_name)?;
        let work_dir = self.prepare_emulator_working_dir(emu_name, &package)?;

        let exit_hint = if emu_name == "v68" { "Type 'sync' before pressing Ctrl-]" }
            else { "Press Ctrl-] or type 'shutdown' to exit" };
        println!(
            "{} Starting interactive session on {} ({exit_hint})",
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
    ) -> Result<(String, u8)> {
        let emulator = self.config.target.emulator.as_str();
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
            // The Virtual68 disk predates the shutdown utility. Flush it before returning the status.
            let sync = if emulator == "v68" { "sync; " } else { "" };
            let shutdown = match emulator {
                "v68" => "",
                // Follow the Mini68K image's disk shutdown sequence without the init runlevel change.
                "mini68k" => "; umount -a; remount -n / ro && halt",
                _ => "; shutdown",
            };
            let script = format!("( {command_line} ); status=$?; {sync}echo; echo {STATUS_MARKER}$status{shutdown}");
            let paced_input = matches!(emulator,
                "68knano" | "v68" | "tiny68k" | "rc2014" | "rcbus-z80" | "rcbus-z180" | "rcbus-6502" | "mini68k");
            let start = Instant::now();
            let timeout = Duration::from_secs(self.config.target.timeout);
            let mut pending = String::new();
            let mut output = String::new();
            let mut monitor_answered = false;
            let mut bootdev_answered = false;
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
                pending.extend(chunk.chars().filter(|&ch| ch != '\r' && ch != '\0'));

                if !command_sent {
                    let prompt = pending.trim_end();
                    let response = if !bootdev_answered && prompt.ends_with("bootdev:") {
                        bootdev_answered = true;
                        if emulator == "mini68k" { "hda2\r".into() }
                        else { format!("{}\r", ide_root_device(emulator).unwrap_or(0)) }
                    } else if emulator == "mini68k" && !monitor_answered && prompt.ends_with("]:") {
                        "\r".into()
                    } else if emulator == "mini68k" && !monitor_answered && prompt.ends_with("-C:/>") {
                        monitor_answered = true;
                        "boot.cmd\r".into()
                    } else if prompt.ends_with("Enter new date:") || prompt.ends_with("Enter new time:") {
                        "\r".into()
                    } else if prompt.ends_with("Continue?") {
                        "no\r".into()
                    } else if prompt.ends_with("login:") {
                        "root\r".into()
                    } else if !monitor_answered && prompt.ends_with("Boot [H=Help]:") {
                        monitor_answered = true;
                        "2\r".into()
                    } else if !monitor_answered && (prompt.ends_with("boot:") || prompt.ends_with("Boot>")
                        || (emulator == "v68" && prompt.lines().last() == Some(">"))) {
                        monitor_answered = true;
                        "b\r".into()
                    } else if matches!(pending.lines().last(), Some("# " | "$ ")) {
                        command_sent = true;
                        format!("{script}\r")
                    } else {
                        continue;
                    };
                    write_guest_input(&mut writer, response.as_bytes(), paced_input)?;
                    pending.clear();
                } else if status.is_none() {
                    while let Some(end) = pending.find('\n') {
                        let line = &pending[..end];
                        if let Some(code) = line.strip_prefix(STATUS_MARKER).and_then(|code| code.trim().parse::<u8>().ok()) {
                            if output.ends_with('\n') {
                                output.pop(); // Remove the separator emitted before the status.
                            }
                            if emulator == "v68" {
                                return Ok((output, code));
                            }
                            status = Some(code);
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
                if let Some(code) = status {
                    if halted(&pending) {
                        return Ok((output, code));
                    }
                }
            }
        })();

        let _ = child.kill();
        let _ = child.wait();
        result
    }
}

fn write_guest_input(writer: &mut dyn Write, bytes: &[u8], paced: bool) -> std::io::Result<()> {
    if !paced {
        return writer.write_all(bytes);
    }
    // Let the emulated UART and guest terminal consume each character before sending the next.
    for byte in bytes {
        writer.write_all(&[*byte])?;
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

fn halted(output: &str) -> bool {
    output.lines().any(|line| {
        let line = line.trim();
        let line = line.trim_start_matches("# ").trim_start_matches("$ ");
        matches!(line, "Halted." | "System halted" | "System halted.")
    })
}
