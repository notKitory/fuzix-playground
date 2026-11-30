use crate::toolchain::{
    asset_request, install_directory, replace_file, request_asset, unpack_asset,
};
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{hash_map::DefaultHasher, BTreeMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const RELEASE: &str = "sdk-full-v1";

#[derive(Deserialize)]
struct Index {
    schema: u32,
    asset: String,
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
        let installed = fs::read_to_string(&pointer)
            .ok()
            .filter(|asset| self.valid_asset(asset.trim()))
            .map(|asset| cache.join(asset.trim()))
            .filter(|directory| self.valid(directory, repo));

        let index_name = format!("bundle-{}.json", self.host);
        let response = match asset_request(repo, RELEASE, &index_name)
            .timeout(Duration::from_secs(10))
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(404 | 500..=599, _)) | Err(ureq::Error::Transport(_)) => {
                return Ok(installed);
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
        let destination = cache.join(&index.asset);
        if !destination.is_dir() {
            let result = install_directory(&destination, |directory| {
                let response = request_asset(repo, RELEASE, &index.asset)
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
        if installed.as_ref() != Some(&destination) {
            replace_file(&pointer, index.asset.as_bytes())?;
        }
        Ok(Some(destination))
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
