use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{hash_map::DefaultHasher, BTreeMap};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Index {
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

    pub(crate) fn adjacent_file(&self, repo: &str, release: &str, asset: &str) -> Option<PathBuf> {
        let executable = std::env::current_exe().ok()?;
        let directory = executable.parent()?;
        self.valid(directory, repo)
            .then(|| Self::find_file(directory, release, asset))
            .flatten()
    }

    pub(crate) fn file(&self, repo: &str, release: &str, asset: &str) -> Option<PathBuf> {
        if let Some(file) = self.adjacent_file(repo, release, asset) {
            return Some(file);
        }
        if !self.resolved.borrow().contains_key(repo) {
            let directory = self.cached_bundle(repo);
            self.resolved.borrow_mut().insert(repo.to_owned(), directory);
        }
        self.resolved.borrow()[repo]
            .as_ref()
            .and_then(|directory| Self::find_file(directory, release, asset))
    }

    fn find_file(directory: &Path, release: &str, asset: &str) -> Option<PathBuf> {
        if !component(release) || !component(asset) {
            return None;
        }
        let release = if release == "latest" { "prebuilt-latest" } else { release };
        let file = directory.join("releases").join(release).join(asset);
        file.is_file().then_some(file)
    }

    fn cached_bundle(&self, repo: &str) -> Option<PathBuf> {
        let mut hash = DefaultHasher::new();
        repo.hash(&mut hash);
        let cache = self.cache.join(format!("{:016x}", hash.finish())).join(self.host);
        let pointer = fs::read_to_string(cache.join("current")).ok()?;
        let asset = serde_json::from_str::<Index>(&pointer)
            .map_or_else(|_| pointer.trim().to_owned(), |index| index.asset);
        let digest = asset.strip_prefix(&format!("fuzix-full-{}-", self.host))?
            .strip_suffix(".tar.gz")?;
        if !crate::toolchain::is_sha256(digest) {
            return None;
        }
        let directory = cache.join(asset);
        self.valid(&directory, repo).then_some(directory)
    }

    fn valid(&self, directory: &Path, repo: &str) -> bool {
        fs::read_to_string(directory.join("platform")).is_ok_and(|value| value.trim() == self.host)
            && fs::read_to_string(directory.join("repository"))
                .is_ok_and(|value| value.trim().eq_ignore_ascii_case(repo))
            && directory.join("releases/sdk-catalog-v1/catalog.json").is_file()
    }
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+-._".contains(&byte))
}
