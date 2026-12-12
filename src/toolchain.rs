use crate::bundle::Bundles;
use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use indicatif::{ProgressBar, ProgressStyle};
use serde::Deserialize;
use std::cell::{OnceCell, RefCell};
use std::collections::{hash_map::DefaultHasher, BTreeMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tar::Archive;

pub(crate) const SDK_REPO: &str = "notKitory/fuzix-sh";
const SDK_RELEASE: &str = "prebuilt-latest";

#[derive(Deserialize)]
struct ComponentIndex {
    schema: u32,
    #[serde(default)]
    assets: BTreeMap<String, String>,
}

pub struct ToolchainManager {
    base_dir: PathBuf,
    arch: &'static str,
    repo: String,
    release: String,
    sdk_cache: OnceCell<PathBuf>,
    emulator_cache: PathBuf,
    bundles: Bundles,
    indexes: RefCell<BTreeMap<(String, String), BTreeMap<String, String>>>,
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
            sdk_cache: OnceCell::new(), emulator_cache, bundles, indexes: RefCell::default() })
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

    pub(crate) fn bundled_file(&self, repo: &str, release: &str, asset: &str) -> Option<PathBuf> {
        self.bundles.file(repo, release, asset)
    }

    pub(crate) fn adjacent_file(&self, repo: &str, release: &str, asset: &str) -> Option<PathBuf> {
        self.bundles.adjacent_file(repo, release, asset)
    }

    pub(crate) fn unpack_package(&self, repo: &str, release: &str, asset: &str, directory: &Path) -> Result<()> {
        let expected = asset.strip_suffix(".tar.gz").and_then(|name| name.rsplit_once('-'))
            .map(|(_, checksum)| checksum)
            .filter(|value| is_sha256(value))
            .or_else(|| release.strip_prefix("sdk-tools-")?.rsplit_once('-')
                .map(|(_, checksum)| checksum).filter(|value| is_sha256(value)));
        if let Some(path) = self.bundled_file(repo, release, asset) {
            return extract_file(&path, expected, directory)
                .with_context(|| format!("Could not extract bundled package {asset}"));
        }
        let response = request_asset(repo, release, asset)
            .with_context(|| format!("Could not download {release}/{asset}"))?;
        unpack_asset(response, asset, expected, directory)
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
        let sdk = self.ensure_component(SDK_REPO, SDK_RELEASE, &[asset], &self.sdk_dir(),
                                        |path| self.check_sdk(path))?;
        self.check_sdk(self.sdk_cache.get_or_init(|| sdk))
    }

    pub fn ensure_m68k_sdk(&self) -> Result<PathBuf> {
        let sdk = self.base_dir.join("sdk-packages").join(self.arch).join("m68k").join(SDK_RELEASE);
        let required = &[
            "bin/m68k-elf-gcc", "bin/fuzix-m68k-cc", "fuzix/tools/elf2aout",
            "fuzix/elf2flt.ld", "fuzix/include/stdio.h", "fuzix/include/68000/stdint.h",
            "fuzix/libs/crt0_68000.o", "fuzix/libs/libc68000.a",
        ];
        let asset = format!("fuzix-sdk-m68k-{}.tar.gz", self.arch);
        self.ensure_component(SDK_REPO, SDK_RELEASE, &[asset], &sdk, |path| {
            self.check_platform(path)?;
            require_files(path, required)
        })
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
        let mut assets = vec![format!("fuzix-emulator-{name}-{}.tar.gz", self.arch)];
        if name == "cpmsim" {
            assets.push(format!("z80pack-runtime-{}.tar.gz", self.arch));
        }
        let release = if self.repo.eq_ignore_ascii_case(SDK_REPO) && self.release == "latest" {
            SDK_RELEASE
        } else {
            &self.release
        };
        self.ensure_component(&self.repo, release, &assets, &directory, |path| require_files(path, needed))
    }

    fn component_checksum(&self, repo: &str, release: &str, assets: &[String]) -> Option<(usize, String)> {
        let key = (repo.to_owned(), release.to_owned());
        let mut indexes = self.indexes.borrow_mut();
        let index = indexes.entry(key).or_insert_with(|| {
            let marker = format!("bundle-cli-{}.json", self.arch);
            let response = asset_request(repo, release, &marker).timeout(Duration::from_secs(8)).call();
            response.ok()
                .and_then(|response| serde_json::from_reader::<_, ComponentIndex>(response.into_reader().take(128 * 1024)).ok())
                .filter(|index| index.schema == 1)
                .map_or_else(BTreeMap::new, |index| index.assets)
        });
        assets.iter().enumerate().find_map(|(position, asset)| {
            index.get(asset).filter(|hash| is_sha256(hash)).map(|hash| (position, hash.clone()))
        })
    }

    fn ensure_component(
        &self, repo: &str, release: &str, assets: &[String], old: &Path,
        validate: impl Fn(&Path) -> Result<()>,
    ) -> Result<PathBuf> {
        let mut path = old.as_os_str().to_os_string();
        path.push(".versions");
        let versions = PathBuf::from(path);
        let current = versions.join("current");
        let install = |path: &Path, install: &dyn Fn(&Path) -> Result<()>| -> Result<()> {
            if !path.is_dir() {
                install_directory(path, |work| {
                    install(work)?;
                    validate(work)
                })?;
            }
            validate(path)
        };
        for asset in assets {
            if let Some(archive) = self.adjacent_file(repo, release, asset) {
                let path = versions.join(checksum(&archive)?);
                install(&path, &|work| extract_file(&archive, None, work))?;
                return Ok(path);
            }
        }

        let saved = fs::read_to_string(&current).ok().filter(|value| is_sha256(value))
            .map(|value| versions.join(value)).filter(|path| validate(path).is_ok())
            .or_else(|| validate(old).is_ok().then(|| old.to_path_buf()));
        let mut update_error = None;
        if let Some((position, hash)) = self.component_checksum(repo, release, assets) {
            let asset = &assets[position];
            let path = versions.join(&hash);
            let result = install(&path, &|work| {
                let response = request_asset(repo, release, asset)?;
                unpack_asset(response, asset, Some(&hash), work)
            });
            match result {
                Ok(()) => {
                    if fs::read_to_string(&current).ok().as_deref() != Some(&hash) {
                        replace_file(&current, hash.as_bytes())?;
                    }
                    return Ok(path);
                }
                Err(error) => update_error = Some(error.context(format!("Could not update {asset}"))),
            }
        }
        if let Some(path) = saved {
            if let Some(error) = update_error {
                eprintln!("{error:#}. Using the installed component.");
            }
            return Ok(path);
        }
        for asset in assets {
            if let Some(archive) = self.bundled_file(repo, release, asset) {
                let path = versions.join(checksum(&archive)?);
                install(&path, &|work| extract_file(&archive, None, work))?;
                return Ok(path);
            }
        }
        if let Some(error) = update_error {
            return Err(error);
        }
        install(old, &|work| {
            for asset in assets {
                match request_asset(repo, release, asset) {
                    Ok(response) => return unpack_asset(response, asset, None, work),
                    Err(ureq::Error::Status(404, _)) => continue,
                    Err(error) => return Err(error).with_context(|| format!("Could not download {asset}")),
                }
            }
            bail!("No component archive found on {repo}/{release}: {}", assets.join(", "))
        })?;
        Ok(old.to_path_buf())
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

fn unpack_asset(response: ureq::Response, asset: &str, expected: Option<&str>, destination: &Path) -> Result<()> {
    let bar = response.header("Content-Length").and_then(|length| length.parse().ok())
        .map_or_else(ProgressBar::new_spinner, ProgressBar::new);
    bar.set_style(ProgressStyle::with_template("  {spinner:.green} {bytes} {binary_bytes_per_sec}")?);
    let mut download = bar.wrap_read(response.into_reader());
    let result = if let Some(expected) = expected {
        let archive = destination.join(".download");
        io::copy(&mut download, &mut fs::File::create(&archive)?)?;
        verify_checksum(&archive, expected)?;
        let reader = fs::File::open(&archive)?;
        fs::remove_file(archive)?;
        Archive::new(GzDecoder::new(reader)).unpack(destination)
    } else {
        Archive::new(GzDecoder::new(download)).unpack(destination)
    };
    bar.finish_and_clear();
    result.with_context(|| format!("Could not extract package {asset}"))
}

fn extract_file(path: &Path, expected: Option<&str>, destination: &Path) -> Result<()> {
    if let Some(expected) = expected {
        verify_checksum(path, expected)?;
    }
    Archive::new(GzDecoder::new(fs::File::open(path)?)).unpack(destination)?;
    Ok(())
}

fn checksum(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0; 64 * 1024];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        digest.update(&buffer[..size]);
    }
    Ok(digest.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn verify_checksum(path: &Path, expected: &str) -> Result<()> {
    if !checksum(path)?.eq_ignore_ascii_case(expected) {
        bail!("SHA-256 mismatch for the FUZIX package");
    }
    Ok(())
}

pub(crate) fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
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
