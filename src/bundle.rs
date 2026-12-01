use crate::toolchain::{
    asset_request, install_directory, replace_file, request_asset, unpack_asset,
};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{hash_map::DefaultHasher, BTreeMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RELEASE: &str = "sdk-full-v1";

#[derive(Deserialize, Serialize)]
struct Index {
    schema: u32,
    asset: String,
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    sdk_generation: u64,
}

impl Index {
    fn freshness(&self) -> (u64, u64) {
        (self.sdk_generation, self.generation)
    }
}

pub(crate) struct Bundles {
    cache: PathBuf,
    host: &'static str,
    resolved: RefCell<BTreeMap<String, Option<PathBuf>>>,
}

impl Bundles {
    pub(crate) fn new(cache: PathBuf, host: &'static str) -> Self {
        Self {
            cache,
            host,
            resolved: RefCell::new(BTreeMap::new()),
        }
    }

    pub(crate) fn ensure(&self, repo: &str) -> Result<Option<PathBuf>> {
        if let Some(result) = self.resolved.borrow().get(repo) {
            return Ok(result.clone());
        }
        let result = self.resolve(repo)?;
        self.resolved
            .borrow_mut()
            .insert(repo.to_string(), result.clone());
        Ok(result)
    }

    pub(crate) fn file(&self, repo: &str, release: &str, asset: &str) -> Result<Option<PathBuf>> {
        if !component(release) || !component(asset) {
            return Ok(None);
        }
        let release = if release == "latest" {
            "prebuilt-latest"
        } else {
            release
        };
        Ok(self.ensure(repo)?.and_then(|directory| {
            let file = directory.join("releases").join(release).join(asset);
            file.is_file().then_some(file)
        }))
    }

    fn resolve(&self, repo: &str) -> Result<Option<PathBuf>> {
        if let Ok(executable) = std::env::current_exe() {
            if let Some(directory) = executable.parent() {
                if self.valid(directory, repo) {
                    return Ok(Some(directory.to_path_buf()));
                }
            }
        }
        let mut hash = DefaultHasher::new();
        repo.hash(&mut hash);
        let cache = self
            .cache
            .join(format!("{:016x}", hash.finish()))
            .join(self.host);
        let pointer = cache.join("current");
        let cached_index = fs::read_to_string(&pointer)
            .ok()
            .map(|value| {
                serde_json::from_str::<Index>(&value).unwrap_or_else(|_| Index {
                    schema: 1,
                    asset: value.trim().to_owned(),
                    generation: 0,
                    sdk_generation: 0,
                })
            })
            .filter(|index| {
                self.valid_asset(&index.asset) && self.valid(&cache.join(&index.asset), repo)
            });
        let installed = cached_index.as_ref().map(|index| cache.join(&index.asset));

        let host_release = format!("{RELEASE}-{}", self.host);
        let cross_release = format!("{host_release}-cross");
        let mut best = self
            .index(repo, &host_release)?
            .map(|index| (&host_release[..], index, true));
        if self.host == "darwin-arm64" {
            if let Some(index) = self.index(repo, &cross_release)? {
                if best
                    .as_ref()
                    .is_none_or(|(_, native, _)| index.freshness() > native.freshness())
                {
                    best = Some((&cross_release[..], index, false));
                }
            }
        }
        if best.is_none() && installed.is_none() {
            best = self
                .index(repo, RELEASE)?
                .map(|index| (RELEASE, index, true));
        }
        let Some((release, index, native)) = best else {
            return Ok(installed);
        };
        if cached_index.as_ref().is_some_and(|cached| {
            cached.freshness() > index.freshness()
                || (cached.freshness() == index.freshness() && !native)
        }) {
            return Ok(installed);
        }
        let destination = cache.join(&index.asset);
        if !destination.is_dir() {
            let result = install_directory(&destination, |directory| {
                let response = request_asset(repo, release, &index.asset)
                    .context("Could not download the complete FUZIX package")?;
                unpack_asset(response, &index.asset, directory)?;
                if !self.valid(directory, repo) {
                    bail!(
                        "The complete SDK archive does not match {repo} on {}",
                        self.host
                    );
                }
                Ok(())
            });
            if let Err(error) = result {
                if installed.is_some() {
                    eprintln!("Could not update the complete SDK package: {error:#}");
                    return Ok(installed);
                }
                return Err(error);
            }
        }
        if !self.valid(&destination, repo) {
            bail!("Invalid cached complete FUZIX package");
        }
        if cached_index.as_ref().is_none_or(|cached| {
            cached.asset != index.asset || cached.freshness() != index.freshness()
        }) {
            replace_file(&pointer, &serde_json::to_vec(&index)?)?;
        }
        Ok(Some(destination))
    }

    fn index(&self, repo: &str, release: &str) -> Result<Option<Index>> {
        let name = format!("bundle-{}.json", self.host);
        let response = match asset_request(repo, release, &name)
            .timeout(Duration::from_secs(8))
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(404 | 500..=599, _)) | Err(ureq::Error::Transport(_)) => {
                return Ok(None)
            }
            Err(error) => {
                return Err(error).context("Could not read the complete SDK package index")
            }
        };
        let index: Index = serde_json::from_reader(response.into_reader().take(64 * 1024))
            .context("Invalid complete SDK package index")?;
        if index.schema != 1 || !self.valid_asset(&index.asset) {
            bail!("Invalid complete SDK archive in the package index");
        }
        Ok(Some(index))
    }

    fn valid_asset(&self, asset: &str) -> bool {
        let prefix = format!("fuzix-full-{}-", self.host);
        asset
            .strip_prefix(&prefix)
            .and_then(|asset| asset.strip_suffix(".tar.gz"))
            .is_some_and(|hash| {
                hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
    }

    fn valid(&self, directory: &Path, repo: &str) -> bool {
        fs::read_to_string(directory.join("platform")).is_ok_and(|value| value.trim() == self.host)
            && fs::read_to_string(directory.join("repository"))
                .is_ok_and(|value| value.trim().eq_ignore_ascii_case(repo))
            && directory
                .join("releases/sdk-catalog-v1/catalog.json")
                .is_file()
    }
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-._".contains(&byte))
}
