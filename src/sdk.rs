use crate::toolchain::{
    asset_request, install_directory, replace_file, ToolchainManager, SDK_REPO,
};
use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use serde::{de::DeserializeOwned, Deserialize};
use std::collections::{hash_map::DefaultHasher, BTreeMap};
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use tar::Archive;

const CATALOG_RELEASE: &str = "sdk-catalog-v1";
const SCHEMA: u32 = 1;

#[derive(Deserialize)]
struct Catalog {
    schema: u32,
    refs: BTreeMap<String, String>,
    latest: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default)]
    manifests: BTreeMap<String, String>,
    #[serde(default)]
    revision_releases: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Revision {
    schema: u32,
    commit: String,
    targets: BTreeMap<String, Target>,
    packages: BTreeMap<String, Package>,
    tools: BTreeMap<String, Tools>,
    source_asset: String,
    source_release: Option<String>,
    #[serde(skip)]
    release: String,
}

#[derive(Deserialize)]
struct Target {
    cpu: Option<String>,
    user_cpu: Option<String>,
    hosts: BTreeMap<String, Availability>,
}

#[derive(Deserialize)]
struct Availability {
    status: String,
    detail: Option<String>,
    package: Option<Package>,
}

impl Availability {
    fn usable(&self) -> bool {
        matches!(self.status.as_str(), "bundled" | "local")
    }
}

#[derive(Deserialize)]
struct Package {
    asset: String,
    tools: Option<Tools>,
    release: Option<String>,
}

#[derive(Deserialize)]
struct Tools {
    release: String,
    asset: String,
}

pub struct Registry<'a> {
    manager: &'a ToolchainManager,
    repo: String,
    cache: PathBuf,
}

impl<'a> Registry<'a> {
    pub fn new(manager: &'a ToolchainManager) -> Result<Self> {
        let repo = std::env::var("FUZIX_SDK_REPO").unwrap_or_else(|_| SDK_REPO.to_string());
        let (owner, name) = repo
            .split_once('/')
            .context("Expected FUZIX_SDK_REPO in owner/repository form")?;
        if !valid_name(owner) || !valid_name(name) {
            bail!("Invalid SDK repository {repo:?}");
        }
        let cache = manager.registry_cache(&repo);
        Ok(Self {
            manager,
            repo,
            cache,
        })
    }

    pub fn list(&self, reference: &str) -> Result<()> {
        let reference = if reference == "latest" {
            "master"
        } else {
            reference
        };
        let commit = self.resolve(reference, None)?;
        let revision = self.revision(&commit, is_commit(reference))?;
        println!("FUZIX {commit} on {}", self.manager.host());
        for (name, target) in &revision.targets {
            let cpu = target.cpu.as_deref().unwrap_or("?");
            let user_cpu = target.user_cpu.as_deref().unwrap_or("?");
            let availability = target.hosts.get(self.manager.host());
            let status = availability.map_or("unavailable", |entry| entry.status.as_str());
            print!("{name:<23} {cpu:<9} {user_cpu:<9} {status}");
            if let Some(detail) = availability.and_then(|entry| entry.detail.as_deref()) {
                print!("  {detail}");
            }
            println!();
        }
        Ok(())
    }

    pub fn build(
        &self,
        platform: &str,
        reference: &str,
        source: &Path,
        output: Option<PathBuf>,
        make_targets: Option<Vec<String>>,
        from_source: bool,
    ) -> Result<PathBuf> {
        if !valid_name(platform) {
            bail!("Invalid FUZIX board {platform:?}");
        }
        let commit = self.resolve(reference, Some(platform))?;
        let host = self.manager.host();
        let revision = self.revision(&commit, false)?;
        let cached_ready = revision
            .targets
            .get(platform)
            .and_then(|target| target.hosts.get(host))
            .is_some_and(Availability::usable);
        let revision = if from_source || !cached_ready {
            self.revision(&commit, true)?
        } else {
            revision
        };
        let target = revision.targets.get(platform).with_context(|| {
            format!("FUZIX {commit} has no board named {platform:?}. See fuzix targets --fuzix {commit}")
        })?;
        let release = &revision.release;
        let availability = target.hosts.get(host);
        if !from_source {
            let availability =
                availability.context("The catalog has no SDK report for this host")?;
            if !availability.usable() {
                bail!(
                    "SDK for {platform} at FUZIX {commit} on {host}: {}. Try --from-source with a compatible toolchain",
                    availability.detail.as_deref().unwrap_or(&availability.status),
                );
            }
        }
        let supplement = availability.and_then(|result| result.package.as_ref());
        let tool_package = match supplement {
            Some(package) => package.tools.as_ref(),
            None => revision.tools.get(host),
        };
        let tools = tool_package
            .map(|tools| self.install(&tools.release, &tools.asset, "toolchain", None, true))
            .transpose()?;
        let directory = if from_source {
            let kit = self.install(
                revision.source_release.as_deref().unwrap_or(release),
                &revision.source_asset,
                "support/scripts/sdk/package.py",
                Some(&commit),
                false,
            )?;
            self.prepare_source(&kit, &commit, platform, tools.as_deref())?
        } else {
            let package = supplement
                .or_else(|| revision.packages.get(host))
                .context("The catalog has no SDK archive for this host")?;
            self.install(
                package.release.as_deref().unwrap_or(release),
                &package.asset,
                "bin/fuzix-cc",
                Some(&commit),
                true,
            )?
        };
        let mut command = Command::new(directory.join("bin/fuzix-cc"));
        command.env("FUZIX_PLATFORM", platform);
        if let Some(tools) = &tools {
            command.env("FUZIX_BUNDLED_TOOLS", tools);
        } else {
            command.env_remove("FUZIX_BUNDLED_TOOLS");
        }
        eprintln!("FUZIX {commit} · {platform} · {host}");
        if let Some(targets) = make_targets {
            command.arg("--fuzix-make").args(&targets);
            run(command)?;
            return Ok(PathBuf::from(
                targets.first().map(String::as_str).unwrap_or("app"),
            ));
        }
        if !source.is_file() {
            bail!("Source file not found: {}", source.display());
        }
        let destination = output.unwrap_or_else(|| {
            PathBuf::from(".fuzix/bin")
                .join(&commit)
                .join(platform)
                .join(source.file_stem().unwrap_or_else(|| OsStr::new("app")))
        });
        if let Some(parent) = destination
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }
        command.arg(source).arg("-o").arg(&destination);
        run(command)?;
        println!("Built {}", destination.display());
        Ok(destination)
    }

    fn prepare_source(
        &self,
        kit: &Path,
        commit: &str,
        platform: &str,
        tools: Option<&Path>,
    ) -> Result<PathBuf> {
        let mut hash = DefaultHasher::new();
        (
            kit,
            tools,
            std::env::var_os("PATH"),
            std::env::var_os("FUZIX_TOOLCHAIN_BIN"),
            std::env::var_os("FUZIX_SDCC_LIBDIR"),
        )
            .hash(&mut hash);
        let destination = self
            .cache
            .join(format!("sdk-{commit}"))
            .join("local")
            .join(platform)
            .join(format!("{:016x}", hash.finish()));
        if !destination.is_dir() {
            install_directory(&destination, |work| {
                let mut command = Command::new("python3");
                command
                    .arg(kit.join("support/scripts/sdk/package.py"))
                    .arg(kit.join("source"))
                    .args([
                        "--copy-source",
                        "--commit",
                        commit,
                        "--host",
                        self.manager.host(),
                        "--board",
                        platform,
                    ])
                    .arg("--output")
                    .arg(work)
                    .env("PYTHONDONTWRITEBYTECODE", "1");
                if let Some(tools) = tools {
                    command.arg("--tools").arg(tools);
                }
                let status = command
                    .status()
                    .context("Could not start Python 3 to prepare the FUZIX source SDK")?;
                if !status.success() {
                    bail!(
                        "Could not prepare the {platform} source SDK, Python exited with {status}"
                    );
                }
                let host = self.manager.host();
                let report: serde_json::Value = serde_json::from_reader(fs::File::open(
                    work.join(format!("report-{host}.json")),
                )?)?;
                let availability = &report["targets"][platform]["availability"];
                let archive = work.join(format!("fuzix-sdk-{host}.tar.gz"));
                if !archive.is_file() {
                    bail!(
                        "Could not prepare the {platform} SDK: {}",
                        availability["detail"]
                            .as_str()
                            .unwrap_or("no usable runtime")
                    );
                }
                Archive::new(GzDecoder::new(fs::File::open(&archive)?)).unpack(work)?;
                fs::remove_file(&archive)?;
                self.manager.check_platform(work)?;
                Ok(())
            })?;
        }
        Ok(destination)
    }

    fn resolve(&self, reference: &str, platform: Option<&str>) -> Result<String> {
        if is_commit(reference) {
            return Ok(reference.to_ascii_lowercase());
        }
        let catalog = self.catalog(true)?;
        if catalog.schema != SCHEMA {
            bail!("Unsupported FUZIX catalog schema {}", catalog.schema);
        }
        if reference == "latest" {
            if let Some(commit) = platform
                .and_then(|platform| catalog.latest.get(platform))
                .and_then(|hosts| hosts.get(self.manager.host()))
            {
                return checked_commit(commit);
            }
            // Use the head manifest to report why this board has no package.
            return catalog
                .refs
                .get("master")
                .context("The catalog has no master revision")
                .and_then(|commit| checked_commit(commit));
        }
        catalog
            .refs
            .get(reference)
            .or_else(|| catalog.refs.get(&format!("v{reference}")))
            .with_context(|| format!("FUZIX revision {reference:?} is not in the SDK catalog"))
            .and_then(|commit| checked_commit(commit))
    }

    fn revision(&self, commit: &str, refresh: bool) -> Result<Revision> {
        let catalog = self
            .catalog(refresh)
            .ok()
            .filter(|catalog| catalog.schema == SCHEMA);
        let release = catalog
            .as_ref()
            .and_then(|catalog| catalog.revision_releases.get(commit))
            .cloned()
            .unwrap_or_else(|| format!("sdk-{commit}"));
        let asset = catalog
            .and_then(|mut catalog| catalog.manifests.remove(commit))
            .unwrap_or_else(|| "manifest.json".to_string());
        if !valid_name(&asset) || !valid_name(&release) {
            bail!("Invalid SDK manifest location in the catalog");
        }
        let mut revision: Revision = self.metadata(&release, &asset, false)?;
        if revision.schema != SCHEMA || revision.commit != commit {
            bail!("Invalid SDK manifest for FUZIX {commit}");
        }
        revision.release = release;
        Ok(revision)
    }

    fn catalog(&self, refresh: bool) -> Result<Catalog> {
        if let Some(file) =
            self.manager
                .bundled_file(&self.repo, CATALOG_RELEASE, "catalog.json")?
        {
            return serde_json::from_reader(fs::File::open(file)?)
                .context("Invalid bundled SDK catalog");
        }
        let host_release = format!("{CATALOG_RELEASE}-{}", self.manager.host());
        self.metadata(&host_release, "catalog.json", refresh)
            .or_else(|_| self.metadata(CATALOG_RELEASE, "catalog.json", refresh))
    }

    fn metadata<T: DeserializeOwned>(
        &self,
        release: &str,
        asset: &str,
        refresh: bool,
    ) -> Result<T> {
        if let Some(file) = self.manager.bundled_file(&self.repo, release, asset)? {
            return serde_json::from_reader(fs::File::open(file)?)
                .with_context(|| format!("Invalid bundled metadata {release}/{asset}"));
        }
        let cached = self.cache.join(release).join(asset);
        if !refresh {
            if let Ok(file) = fs::File::open(&cached) {
                if let Ok(value) = serde_json::from_reader(file) {
                    return Ok(value);
                }
            }
        }
        match asset_request(&self.repo, release, asset)
            .timeout(Duration::from_secs(10))
            .call()
        {
            Ok(response) => {
                let mut bytes = Vec::new();
                response
                    .into_reader()
                    .take(8 * 1024 * 1024)
                    .read_to_end(&mut bytes)?;
                let decoded = serde_json::from_slice(&bytes)
                    .with_context(|| format!("Invalid {release}/{asset}"))?;
                replace_file(&cached, &bytes)?;
                Ok(decoded)
            }
            Err(error) => {
                if matches!(
                    &error,
                    ureq::Error::Transport(_) | ureq::Error::Status(500..=599, _)
                ) || (refresh && matches!(&error, ureq::Error::Status(404, _)))
                {
                    if let Ok(file) = fs::File::open(&cached) {
                        return serde_json::from_reader(file).context("Invalid cached SDK catalog");
                    }
                }
                Err(error).with_context(|| {
                    format!("Could not fetch {release}/{asset} from {}", self.repo)
                })
            }
        }
    }

    fn install(
        &self,
        release: &str,
        asset: &str,
        required: &str,
        commit: Option<&str>,
        check_host: bool,
    ) -> Result<PathBuf> {
        if !valid_name(release) || !valid_name(asset) {
            bail!("Invalid SDK release or asset name");
        }
        let destination = self.cache.join(release).join(asset);
        let validate = |path: &Path| -> Result<()> {
            if check_host {
                self.manager.check_platform(path)?;
            }
            if let Some(commit) = commit {
                if fs::read_to_string(path.join("commit"))?.trim() != commit {
                    bail!("The SDK archive does not match FUZIX {commit}");
                }
            }
            if !path.join(required).exists() {
                bail!("The SDK archive is missing {required}");
            }
            Ok(())
        };
        if !destination.is_dir() {
            install_directory(&destination, |work| {
                self.manager
                    .unpack_package(&self.repo, release, asset, work)?;
                validate(work)
            })?;
        }
        validate(&destination)?;
        Ok(destination)
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-._".contains(&byte))
}

fn is_commit(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn checked_commit(value: &str) -> Result<String> {
    if !is_commit(value) {
        bail!("Invalid FUZIX commit in SDK catalog");
    }
    Ok(value.to_ascii_lowercase())
}

fn run(mut command: Command) -> Result<()> {
    let status = command
        .status()
        .context("Could not start the SDK compiler driver")?;
    if !status.success() {
        bail!("SDK compiler driver failed with {status}");
    }
    Ok(())
}
