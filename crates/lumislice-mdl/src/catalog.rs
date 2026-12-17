use crate::download::{HttpClient, UrlGuard};
use crate::trust::{bundled_suite_index, suite_public_keys, IndexSource, SuiteIndex};
use crate::util::{atomic_write, sha256_bytes};
use crate::{AppManifest, Error, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const BUNDLED_MANIFEST_JSON: &[u8] = include_bytes!("../data/mdl.json");
const INDEX_LIMIT: u64 = 16 * 1024 * 1024;
const SIGNATURE_LIMIT: u64 = 4096;

pub fn bundled_manifest() -> Result<AppManifest> {
    AppManifest::from_slice(BUNDLED_MANIFEST_JSON, &BTreeMap::new())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CatalogOrigin {
    Bundled,
    Cache,
    Remote,
    Local,
}

#[derive(Clone, Debug)]
pub struct SignedCatalog {
    index: SuiteIndex,
    raw: Vec<u8>,
    signature: Vec<u8>,
    origin: CatalogOrigin,
}

impl SignedCatalog {
    pub fn index(&self) -> &SuiteIndex {
        &self.index
    }

    pub fn origin(&self) -> CatalogOrigin {
        self.origin
    }

    pub fn same_revision(&self, other: &Self) -> bool {
        self.index.sha256 == other.index.sha256
    }
}

#[derive(Clone, Debug)]
pub struct CatalogLoad {
    pub catalog: SignedCatalog,
    pub warning: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CatalogStore {
    index_path: PathBuf,
    signature_path: PathBuf,
}

impl CatalogStore {
    pub fn at(state_dir: impl Into<PathBuf>) -> Self {
        let state_dir = state_dir.into();
        Self {
            index_path: state_dir.join("mdl-index.json"),
            signature_path: state_dir.join("mdl-index.json.sig"),
        }
    }

    pub fn load(&self) -> Result<CatalogLoad> {
        let bundled = bundled_suite_index()?;
        let make_bundled = || SignedCatalog {
            index: bundled.index().clone(),
            raw: crate::trust::BUNDLED_INDEX_JSON.to_vec(),
            signature: crate::trust::BUNDLED_INDEX_SIGNATURE.to_vec(),
            origin: CatalogOrigin::Bundled,
        };
        let raw = match read_limited(&self.index_path, INDEX_LIMIT) {
            Ok(raw) => raw,
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(CatalogLoad {
                    catalog: make_bundled(),
                    warning: None,
                });
            }
            Err(error) => {
                return Ok(CatalogLoad {
                    catalog: make_bundled(),
                    warning: Some(error.to_string()),
                });
            }
        };
        let signature = match read_limited(&self.signature_path, SIGNATURE_LIMIT) {
            Ok(signature) => signature,
            Err(error) => {
                return Ok(CatalogLoad {
                    catalog: make_bundled(),
                    warning: Some(error.to_string()),
                });
            }
        };
        match accept_signed(&bundled, raw, signature, CatalogOrigin::Cache) {
            Ok(catalog) => Ok(CatalogLoad {
                catalog,
                warning: None,
            }),
            Err(error) => Ok(CatalogLoad {
                catalog: make_bundled(),
                warning: Some(error.to_string()),
            }),
        }
    }

    pub fn import(&self, index_path: &Path, signature_path: &Path) -> Result<SignedCatalog> {
        let raw = read_limited(index_path, INDEX_LIMIT)?;
        let signature = read_limited(signature_path, SIGNATURE_LIMIT)?;
        let catalog = accept_signed(
            &bundled_suite_index()?,
            raw,
            signature,
            CatalogOrigin::Local,
        )?;
        self.save(&catalog)?;
        Ok(catalog)
    }

    pub fn refresh(
        &self,
        client: &HttpClient,
        guard: &UrlGuard,
        url: &str,
    ) -> Result<SignedCatalog> {
        let raw = client.get_bytes(url, guard, INDEX_LIMIT as usize)?;
        let mut signature_url = url::Url::parse(url)
            .map_err(|error| Error::Index(format!("invalid catalog URL: {error}")))?;
        signature_url.set_path(&format!("{}.sig", signature_url.path()));
        let signature =
            client.get_bytes(signature_url.as_str(), guard, SIGNATURE_LIMIT as usize)?;
        let catalog = accept_signed(
            &bundled_suite_index()?,
            raw,
            signature,
            CatalogOrigin::Remote,
        )?;
        self.save(&catalog)?;
        Ok(catalog)
    }

    pub fn save(&self, catalog: &SignedCatalog) -> Result<()> {
        if sha256_bytes(&catalog.raw) != catalog.index.sha256 {
            return Err(Error::Index(
                "catalog bytes do not match their digest".into(),
            ));
        }
        atomic_write(&self.index_path, &catalog.raw)?;
        atomic_write(&self.signature_path, &catalog.signature)
    }
}

fn accept_signed(
    bundled: &crate::trust::BundledIndex,
    raw: Vec<u8>,
    signature: Vec<u8>,
    origin: CatalogOrigin,
) -> Result<SignedCatalog> {
    let keys = suite_public_keys()?;
    let index = bundled
        .accept_remote(&raw, &signature, &keys)
        .map_err(Error::Index)?;
    debug_assert_eq!(index.source, IndexSource::Remote);
    Ok(SignedCatalog {
        index,
        raw,
        signature,
        origin,
    })
}

fn read_limited(path: &Path, maximum: u64) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path).map_err(|error| Error::io(path, error))?;
    if !metadata.is_file() || metadata.len() > maximum {
        return Err(Error::Index(format!(
            "catalog file {} is not a regular file within its size limit",
            path.display()
        )));
    }
    fs::read(path).map_err(|error| Error::io(path, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_models_have_pinned_sources_and_verified_sizes() {
        let manifest = bundled_manifest().unwrap();
        assert_eq!(manifest.app, "lumislice");
        assert_eq!(manifest.models.len(), 5);
        let bytes: u64 = manifest
            .models
            .iter()
            .flat_map(|model| &model.files)
            .map(|file| file.size)
            .sum();
        assert_eq!(bytes, 9_255_291_328);
        for model in &manifest.models {
            assert_eq!(model.version.len(), 40);
            for file in &model.files {
                assert_eq!(file.sha256.len(), 64);
                let url = file.urls().unwrap().pop().unwrap();
                assert!(url.starts_with("https://huggingface.co/"));
                assert!(url.contains(&model.version));
            }
        }
        assert!(manifest.models.iter().take(2).all(|model| !model.optional));
        assert!(manifest.models.iter().skip(2).all(|model| model.optional));
    }

    #[test]
    fn local_signed_catalog_is_cached_and_reloaded_without_network() {
        let temp = tempfile::tempdir().unwrap();
        let store = CatalogStore::at(temp.path());
        let bundled = store.load().unwrap();
        assert_eq!(bundled.catalog.origin(), CatalogOrigin::Bundled);
        assert!(bundled.warning.is_none());

        let index = temp.path().join("local.json");
        let signature = temp.path().join("local.json.sig");
        fs::write(&index, crate::trust::BUNDLED_INDEX_JSON).unwrap();
        fs::write(&signature, crate::trust::BUNDLED_INDEX_SIGNATURE).unwrap();
        let imported = store.import(&index, &signature).unwrap();
        assert_eq!(imported.origin(), CatalogOrigin::Local);

        let restored = store.load().unwrap();
        assert_eq!(restored.catalog.origin(), CatalogOrigin::Cache);
        assert!(restored.warning.is_none());
        assert!(restored.catalog.same_revision(&imported));
    }

    #[test]
    fn changed_catalog_bytes_or_signature_are_rejected_without_replacing_cache() {
        let temp = tempfile::tempdir().unwrap();
        let store = CatalogStore::at(temp.path());
        let index = temp.path().join("local.json");
        let signature = temp.path().join("local.json.sig");
        fs::write(&index, crate::trust::BUNDLED_INDEX_JSON).unwrap();
        fs::write(&signature, crate::trust::BUNDLED_INDEX_SIGNATURE).unwrap();
        let imported = store.import(&index, &signature).unwrap();

        let mut changed = crate::trust::BUNDLED_INDEX_JSON.to_vec();
        changed.push(b' ');
        fs::write(&index, changed).unwrap();
        assert!(matches!(
            store.import(&index, &signature),
            Err(Error::Index(_))
        ));
        let restored = store.load().unwrap();
        assert!(restored.catalog.same_revision(&imported));
        assert!(restored.warning.is_none());

        fs::write(&index, crate::trust::BUNDLED_INDEX_JSON).unwrap();
        let mut bad_signature = crate::trust::BUNDLED_INDEX_SIGNATURE.to_vec();
        bad_signature[0] ^= 1;
        fs::write(&signature, bad_signature).unwrap();
        assert!(matches!(
            store.import(&index, &signature),
            Err(Error::Index(_))
        ));
        assert!(store.load().unwrap().catalog.same_revision(&imported));
    }
}
