use crate::bundle::Bundles;
use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use indicatif::{ProgressBar, ProgressStyle};
use std::cell::OnceCell;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};
use tar::Archive;

pub(crate) const SDK_REPO: &str = "notKitory/fuzix-sh";
const SDK_RELEASE: &str = "prebuilt-latest";

pub struct ToolchainManager {
    base_dir: PathBuf,
    arch: &'static str,
    repo: String,
    release: String,
    sdk_cache: OnceCell<PathBuf>,
    emulator_cache: PathBuf,
    bundles: Bundles,
}

impl ToolchainManager {
    pub fn new(repo: &str, release: &str) -> Result<Self> {
        let arch = detect_host_arch()?;
        let base_dir = dirs::home_dir()
            .context("Could not determine user home directory")?
            .join(".fuzix");
        let mut hash = DefaultHasher::new();
        (repo, release).hash(&mut hash);
        let emulator_cache = base_dir.join("emulator-packages").join(arch)
            .join(format!("{:016x}", hash.finish()));

        let bundles = Bundles::new(base_dir.join("full-sdk"), arch);
        Ok(Self { base_dir, arch, repo: repo.to_string(), release: release.to_string(),
            sdk_cache: OnceCell::new(), emulator_cache, bundles })
    }

    fn sdk_dir(&self) -> PathBuf {
        self.sdk_cache.get().cloned().unwrap_or_else(|| {
            self.base_dir.join("sdk-packages").join(self.arch).join(SDK_RELEASE)
        })
    }

    pub(crate) fn host(&self) -> &str {
        self.arch
    }

    pub(crate) fn registry_cache(&self, repo: &str) -> PathBuf {
        self.base_dir.join("versioned-sdk").join(repo).join(self.arch)
    }

    pub(crate) fn bundled_file(&self, repo: &str, release: &str, asset: &str) -> Result<Option<PathBuf>> {
        self.bundles.file(repo, release, asset)
    }

    pub(crate) fn unpack_package(&self, repo: &str, release: &str, asset: &str, directory: &Path) -> Result<()> {
        if let Some(path) = self.bundled_file(repo, release, asset)? {
            return Archive::new(GzDecoder::new(fs::File::open(path)?)).unpack(directory)
                .with_context(|| format!("Could not extract bundled package {asset}"));
        }
        let response = request_asset(repo, release, asset)
            .with_context(|| format!("Could not download {release}/{asset}"))?;
        unpack_asset(response, asset, directory)
    }

    pub fn toolchain_dir(&self) -> PathBuf {
        self.sdk_dir().join("toolchain")
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.sdk_dir().join("fuzix")
    }

    pub fn fcc_binary(&self) -> PathBuf {
        self.toolchain_dir().join("bin/fcc-relocatable")
    }

    pub fn ucp_binary(&self) -> PathBuf {
        self.runtime_dir().join("ucp")
    }

    pub fn ensure_sdk(&self) -> Result<()> {
        if let Some(sdk) = self.sdk_cache.get() {
            return self.check_sdk(sdk);
        }
        let asset = format!("fuzix-sdk-{}.tar.gz", self.arch);
        let mut sdk = self.sdk_dir();
        if let Some(archive) = self.bundled_file(SDK_REPO, SDK_RELEASE, &asset)? {
            // A new bundle can replace the SDK without changing its release tag or asset name.
            let mut hash = DefaultHasher::new();
            fs::read(archive)?.hash(&mut hash);
            sdk.set_file_name(format!("{SDK_RELEASE}-{:016x}", hash.finish()));
        }
        if !sdk.is_dir() {
            install_directory(&sdk, |work| {
                self.unpack_package(SDK_REPO, SDK_RELEASE, &asset, work)?;
                self.check_sdk(work)
            })?;
        }
        self.check_sdk(self.sdk_cache.get_or_init(|| sdk))
    }

    pub fn ensure_m68k_sdk(&self) -> Result<PathBuf> {
        self.bundles.ensure(SDK_REPO)?;
        let sdk = self.base_dir.join("sdk-packages").join(self.arch).join("m68k").join(SDK_RELEASE);
        let required = &[
            "bin/m68k-elf-gcc", "bin/fuzix-m68k-cc", "fuzix/tools/elf2aout",
            "fuzix/elf2flt.ld", "fuzix/include/stdio.h", "fuzix/include/68000/stdint.h",
            "fuzix/libs/crt0_68000.o", "fuzix/libs/libc68000.a",
        ];
        if !sdk.is_dir() {
            let asset = format!("fuzix-sdk-m68k-{}.tar.gz", self.arch);
            install_directory(&sdk, |work| {
                self.unpack_package(SDK_REPO, SDK_RELEASE, &asset, work)?;
                self.check_platform(work)?;
                require_files(work, required)
            })?;
        }
        self.check_platform(&sdk)?;
        require_files(&sdk, required)?;
        Ok(sdk)
    }

    fn check_sdk(&self, directory: &Path) -> Result<()> {
        self.check_platform(directory)?;
        require_files(directory, &[
            "toolchain/bin/fcc-relocatable", "toolchain/bin/make", "toolchain/lib/8080/lib8080.a",
            "fuzix/include/stdio.h", "fuzix/libs/crt0_8080.o", "fuzix/libs/libc8080.a",
            "fuzix/tools/binman85", "fuzix/ucp", "fuzix/images/boot.dsk", "fuzix/images/hd-fuzix.dsk",
        ])
    }

    pub(crate) fn check_platform(&self, directory: &Path) -> Result<()> {
        let platform = fs::read_to_string(directory.join("platform"))
            .context("The SDK platform file is missing")?;
        if platform.trim() != self.arch {
            bail!("The SDK is for {}, but this binary is running on {}", platform.trim(), self.arch);
        }
        Ok(())
    }

    pub fn ensure_emulator(&self, name: &str) -> Result<PathBuf> {
        if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)) {
            bail!("Invalid emulator name: {name:?}");
        }
        self.bundles.ensure(&self.repo)?;
        let directory = self.emulator_cache.join(if name == "tiny68k" { "tiny68k-v0.4" } else { name });
        let needed = match name {
            "cpmsim" => &["cpmsim", "srctools/cpmrecv", "srctools/cpmsend"][..],
            "68knano" => &["68knano", "68knano.rom", "disk.img"],
            "v68" => &[name, "boot.dat", "disk.img"],
            "tiny68k" => &[name, "tiny68k.rom", "disk.img"],
            "rc2014" | "rcbus-z80" => &["rc2014", "boot.rom", "disk.img"],
            "rcbus-z180" | "rcbus-6502" => &[name, "boot.rom", "disk.img"],
            "mini68k" => &[name, "disk.img"],
            _ => &[name],
        };
        if !directory.is_dir() {
            let asset = format!("fuzix-emulator-{name}-{}.tar.gz", self.arch);
            install_directory(&directory, |work| {
                if let Some(path) = self.bundled_file(&self.repo, &self.release, &asset)? {
                    Archive::new(GzDecoder::new(fs::File::open(path)?)).unpack(work)?;
                    return require_files(work, needed);
                }
                let legacy = format!("z80pack-runtime-{}.tar.gz", self.arch);
                if name == "cpmsim" {
                    if let Some(path) = self.bundled_file(&self.repo, &self.release, &legacy)? {
                        Archive::new(GzDecoder::new(fs::File::open(path)?)).unpack(work)?;
                        return require_files(work, needed);
                    }
                }
                let response = match request_asset(&self.repo, &self.release, &asset) {
                    // The older release already has a standalone cpmsim package in the same format.
                    Err(ureq::Error::Status(404, _)) if name == "cpmsim" => {
                        request_asset(&self.repo, &self.release, &legacy)
                            .with_context(|| format!("Could not download {asset} or {legacy}"))?
                    }
                    result => result.with_context(|| format!("Could not download {asset}"))?,
                };
                unpack_asset(response, &asset, work)?;
                require_files(work, needed)
            })?;
        }
        require_files(&directory, needed)?;
        Ok(directory)
    }
}

pub(crate) fn request_asset(repo: &str, release: &str, asset: &str) -> std::result::Result<ureq::Response, ureq::Error> {
    eprintln!("Downloading {asset}");
    asset_request(repo, release, asset).call()
}

pub(crate) fn asset_request(repo: &str, release: &str, asset: &str) -> ureq::Request {
    let url = if release == "latest" {
        format!("https://github.com/{repo}/releases/latest/download/{asset}")
    } else {
        format!("https://github.com/{repo}/releases/download/{release}/{asset}")
    };
    ureq::get(&url)
}

pub(crate) fn unpack_asset(response: ureq::Response, asset: &str, destination: &Path) -> Result<()> {
    let bar = response.header("Content-Length").and_then(|length| length.parse().ok())
        .map_or_else(ProgressBar::new_spinner, ProgressBar::new);
    bar.set_style(ProgressStyle::with_template("  {spinner:.green} {bytes} {binary_bytes_per_sec}")?);
    let reader = GzDecoder::new(bar.wrap_read(response.into_reader()));
    let result = Archive::new(reader).unpack(destination);
    bar.finish_and_clear();
    result.with_context(|| format!("Could not extract package {asset}"))
}

pub(crate) fn install_directory(destination: &Path, install: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let parent = destination.parent().context("Missing cache directory")?;
    fs::create_dir_all(parent)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let work = parent.join(format!(".install-{}-{stamp}", process::id()));
    fs::create_dir(&work)?;
    let result = install(&work).and_then(|()| match fs::rename(&work, destination) {
        Ok(()) => Ok(()),
        Err(_) if destination.is_dir() => Ok(()),
        Err(error) => Err(error).with_context(|| format!("Could not install {}", destination.display())),
    });
    if work.is_dir() {
        let _ = fs::remove_dir_all(work);
    }
    result
}

pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing SDK metadata directory")?;
    fs::create_dir_all(parent)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".metadata-{}-{stamp}", process::id()));
    let result = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.with_context(|| format!("Could not cache {}", path.display()))
}

fn require_files(directory: &Path, files: &[&str]) -> Result<()> {
    for file in files {
        let path = directory.join(file);
        if !path.is_file() {
            bail!("Required package file is missing: {}", path.display());
        }
    }
    Ok(())
}

fn detect_host_arch() -> Result<&'static str> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    Ok(match (os, arch) {
        ("macos", "aarch64") => "darwin-arm64",
        ("linux", "x86_64") => "linux-amd64",
        ("linux", "aarch64") => "linux-arm64",
        _ => bail!("Unsupported host OS and architecture: {os}-{arch}"),
    })
}
