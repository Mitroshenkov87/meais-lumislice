use crate::{AppManifest, Result};
use std::collections::BTreeMap;

pub const BUNDLED_MANIFEST_JSON: &[u8] = include_bytes!("../data/mdl.json");

pub fn bundled_manifest() -> Result<AppManifest> {
    AppManifest::from_slice(BUNDLED_MANIFEST_JSON, &BTreeMap::new())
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
}
