use crate::config::FuzixConfig;
use crate::toolchain::ToolchainManager;
use anyhow::{bail, Context, Result};
use colored::Colorize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Compiler<'a> {
    pub config: &'a FuzixConfig,
    pub toolchain: &'a ToolchainManager,
}

impl<'a> Compiler<'a> {
    pub fn new(config: &'a FuzixConfig, toolchain: &'a ToolchainManager) -> Self {
        Self { config, toolchain }
    }

    /// Compile a C source file into a FUZIX binary.
    pub fn compile_source<P: AsRef<Path>>(&self, source: P, output: Option<PathBuf>) -> Result<PathBuf> {
        let src_path = source.as_ref();
        if !src_path.exists() {
            bail!("Source file not found: {}", src_path.display());
        }

        let file_stem = src_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("app");

        let out_dir = PathBuf::from(".fuzix").join("bin");
        fs::create_dir_all(&out_dir)?;

        let final_out = output.unwrap_or_else(|| out_dir.join(file_stem));
        let cpu = &self.config.target.cpu;
        let build_dir = PathBuf::from(".fuzix").join("build").join(cpu).join(file_stem);
        fs::create_dir_all(&build_dir)?;

        println!(
            "{} Compiling {} for CPU {}",
            "==>".cyan().bold(),
            src_path.display().to_string().bold(),
            cpu.yellow().bold()
        );

        let obj_file = build_dir.join(format!("{}.o", file_stem));
        if self.config.target.is_m68k() {
            self.compile_m68k(src_path, &obj_file, &final_out)?;
        } else {
            let b1_file = build_dir.join(format!("{}.b1", file_stem));
            self.compile_fcc(src_path, &obj_file, &b1_file)?;
            fs::copy(&b1_file, &final_out)?;
        }

        println!(
            "{} Built target successfully: {}",
            "✓".green().bold(),
            final_out.display().to_string().bold()
        );

        Ok(final_out)
    }

    fn compile_fcc(&self, src_path: &Path, obj_file: &Path, b1_file: &Path) -> Result<()> {
        let cpu = self.config.target.cpu.as_str();
        let runtime_cpu = if cpu == "z80" { "8080" } else { cpu };
        let fcc = self.toolchain.fcc_binary();
        let runtime = self.toolchain.runtime_dir();
        let libs = runtime.join("libs");
        let crt0 = libs.join(format!("crt0_{runtime_cpu}.o"));
        if !crt0.is_file() || !libs.join(format!("libc{runtime_cpu}.a")).is_file() {
            bail!("The installed FCC SDK has no C runtime for CPU {cpu}; the default package supports 8080 and Z80");
        }
        let toolchain = self.toolchain.toolchain_dir();

        // Step 1: Compile .c to .o
        let mut cmd = Command::new(&fcc);
        cmd.env("FUZIX_ROOT", &runtime)
            .env("FUZIX_FCC_BIN", toolchain.join("bin"))
            .env("FUZIX_FCC_LIB", toolchain.join("lib"))
            .arg(format!("-m{}", cpu))
            .arg("-Os")
            .arg("-D__STDC__")
            .arg("-c")
            .arg(format!("-I{}", runtime.join("include").display()))
            .arg(format!("-I{}", runtime.join("include").join(runtime_cpu).display()))
            .arg(src_path)
            .arg("-o")
            .arg(obj_file);

        let status = cmd
            .status()
            .with_context(|| format!("Failed to run compiler: {}", fcc.display()))?;

        if !status.success() {
            bail!("Compilation failed.");
        }

        // Step 2: Link binary
        let mut link_cmd = Command::new(&fcc);
        if cpu == "z80" {
            link_cmd.arg("-tfuzixrel1");
        }
        link_cmd
            .env("FUZIX_ROOT", &runtime)
            .env("FUZIX_FCC_BIN", toolchain.join("bin"))
            .env("FUZIX_FCC_LIB", toolchain.join("lib"))
            .arg("-s")
            .arg(format!("-m{}", cpu))
            .arg(&crt0)
            .arg(obj_file)
            .arg("-o")
            .arg(b1_file)
            .arg("-M")
            .arg(format!("-L{}", libs.display()))
            .arg(format!("-lc{runtime_cpu}"))
            .arg(format!("-lc{runtime_cpu}"));

        let link_status = link_cmd.status().context("Failed to run linker")?;
        if !link_status.success() {
            bail!("Linking failed.");
        }

        if cpu == "z80" {
            // The fixed-address linker pads the output up to the load address.
            const LOAD_ADDRESS: usize = 0x100;
            let mut image = fs::read(b1_file)?;
            let executable = image.get_mut(LOAD_ADDRESS..)
                .filter(|data| data.starts_with(&[0xA8, 0x80, 1, 0]))
                .context("The FCC linker did not produce a valid Z80 FUZIX image")?;
            executable[3] = 2; // The shared 8080 startup header must require Z80 instructions.
            fs::write(b1_file, executable)?;
        }
        if matches!(cpu, "8080" | "8085" | "z80") {
            let binman = runtime.join("tools").join("binman85");
            let status = Command::new(&binman).arg(b1_file).status().context("Failed to run binman85")?;
            if !status.success() {
                bail!("binman85 failed with exit status {status}");
            }
        }
        Ok(())
    }

    fn compile_m68k(&self, src_path: &Path, obj_file: &Path, output: &Path) -> Result<()> {
        let sdk = self.toolchain.ensure_m68k_sdk()?;
        let runtime = sdk.join("fuzix");
        let cc = sdk.join("bin/fuzix-m68k-cc");
        let cpu = &self.config.target.cpu;
        let status = Command::new(&cc)
            .args(m68k_cflags(cpu, &runtime))
            .arg("-c")
            .arg(src_path)
            .arg("-o")
            .arg(obj_file)
            .status()
            .with_context(|| format!("Failed to run compiler: {}", cc.display()))?;
        if !status.success() {
            bail!("Compilation failed.");
        }

        let libs = runtime.join("libs");
        let status = Command::new(&cc)
            .arg(format!("-mcpu={cpu}"))
            .arg(libs.join("crt0_68000.o"))
            .arg(obj_file)
            .arg(format!("-L{}", libs.display()))
            .arg("-lc68000")
            .arg("-o")
            .arg(output)
            .status()
            .context("Failed to link the Motorola FUZIX executable")?;
        if !status.success() {
            bail!("Motorola FUZIX linking failed.");
        }
        Ok(())
    }

    /// Invoke `make` with FUZIX environment set.
    pub fn make(&self, targets: &[String]) -> Result<()> {
        let toolchain = self.toolchain.toolchain_dir();
        let cpu = self.config.target.cpu.as_str();
        let bin = toolchain.join("bin");
        let base_runtime = self.toolchain.runtime_dir();
        let (fuzix_root, cc, runtime_cpu, cflags, library_flags) = if self.config.target.is_m68k() {
            let sdk = self.toolchain.ensure_m68k_sdk()?;
            let runtime = sdk.join("fuzix");
            let cflags = m68k_cflags(cpu, &runtime).join(" ");
            (runtime, sdk.join("bin/fuzix-m68k-cc"), "68000", cflags, "-lc68000".to_string())
        } else {
            let runtime_cpu = if cpu == "z80" { "8080" } else { cpu };
            let include = base_runtime.join("include");
            let cflags = format!("-m{cpu} -Os -D__STDC__ -I{} -I{}", include.display(), include.join(runtime_cpu).display());
            (base_runtime.clone(), self.toolchain.fcc_binary(), runtime_cpu, cflags, format!("-lc{runtime_cpu} -lc{runtime_cpu}"))
        };
        let link_mode = match cpu {
            "z80" => "-mz80 -tfuzixrel1".to_string(),
            "68000" | "68010" | "68020" => format!("-mcpu={cpu}"),
            _ => format!("-m{cpu}"),
        };
        let inherited_path = env::var_os("PATH").unwrap_or_default();
        let path = env::join_paths([cc.parent().context("Missing compiler directory")?, bin.as_path()]
            .into_iter().map(Path::to_path_buf).chain(env::split_paths(&inherited_path)))?;

        let mut cmd = Command::new(bin.join("make"));
        let build_dir = env::current_dir()?.join(".fuzix/build").join(cpu);
        cmd.env("FUZIX_ROOT", &fuzix_root)
            .env("FUZIX_BUILD_DIR", build_dir)
            .env("PATH", path)
            .env("FUZIX_FCC_BIN", bin)
            .env("FUZIX_FCC_LIB", toolchain.join("lib"))
            .env("FUZIX_CPU", cpu)
            .env("FUZIX_CC", cc)
            .env("FUZIX_BINMAN85", base_runtime.join("tools/binman85"))
            .env("FUZIX_CFLAGS", cflags)
            .env("FUZIX_LDFLAGS", format!("{link_mode} -L{}", fuzix_root.join("libs").display()))
            .env("FUZIX_CRT0", fuzix_root.join("libs").join(format!("crt0_{runtime_cpu}.o")))
            .env("FUZIX_LIBS", library_flags);

        for target in targets {
            cmd.arg(target);
        }

        let status = cmd.status().context("Failed to run make")?;
        if !status.success() {
            bail!("Make failed with exit code {}", status);
        }

        Ok(())
    }
}

fn m68k_cflags(cpu: &str, runtime: &Path) -> [String; 8] {
    let include = runtime.join("include");
    [
        format!("-mcpu={cpu}"), "-msoft-float".into(), "-Os".into(), "-std=gnu11".into(),
        "-fno-builtin".into(), "-fno-strict-aliasing".into(),
        format!("-I{}", include.display()), format!("-I{}", include.join("68000").display()),
    ]
}
