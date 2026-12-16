use lumislice_mdl::download::{DownloadOptions, Downloader, HttpClient, UrlGuard};
use lumislice_mdl::state::{remember_verified_blob, SharedManifest};
use lumislice_mdl::view::ViewBuilder;
use lumislice_mdl::{
    bundled_manifest, AppManifest, BlobStatus, CatalogOrigin, CatalogStore, Error, SignedCatalog,
    Store, StoreFile, SuitePaths,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone)]
pub(crate) struct ModelStore {
    paths: SuitePaths,
}

pub(crate) struct ModelDownload {
    pub model_id: String,
    pub version: String,
    pub catalog_sha256: String,
    pub files: Vec<DownloadFile>,
    paths: SuitePaths,
}

pub(crate) struct DownloadFile {
    pub file: StoreFile,
    pub urls: Vec<String>,
}

impl ModelStore {
    pub fn discover() -> Result<Self, String> {
        Ok(Self {
            paths: SuitePaths::discover().map_err(|error| error.to_string())?,
        })
    }

    #[cfg(test)]
    pub fn with_models(home: PathBuf, models: PathBuf) -> Self {
        Self {
            paths: SuitePaths::with_models(home, models),
        }
    }

    pub fn list(&self) -> Result<Value, String> {
        let loaded = self.load()?;
        let store = Store::new(self.paths.models_dir());
        let models = loaded
            .manifest
            .models
            .iter()
            .map(|model| {
                let files = model
                    .files
                    .iter()
                    .map(|file| {
                        let store_file = store_file(file)?;
                        let status = store.verify_or_reuse(&store_file)?;
                        Ok(json!({
                            "path": file.path,
                            "size": file.size,
                            "sha256": store_file.sha256,
                            "status": blob_status(status),
                        }))
                    })
                    .collect::<Result<Vec<_>, Error>>()
                    .map_err(|error| error.to_string())?;
                let installed = !files.is_empty()
                    && files
                        .iter()
                        .all(|file| matches!(file["status"].as_str(), Some("ready" | "verified")));
                Ok(json!({
                    "model_id": model.id,
                    "version": model.version,
                    "label": model.label,
                    "purpose": model.purpose,
                    "group": model.group,
                    "optional": model.optional,
                    "on_demand": model.on_demand,
                    "available": model.available(),
                    "installed": installed,
                    "bytes": model.files.iter().map(|file| file.size).sum::<u64>(),
                    "files": files,
                }))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let index = loaded.catalog.index();
        Ok(json!({
            "catalog": {
                "origin": catalog_origin(loaded.catalog.origin()),
                "sha256": index.sha256,
                "head": index.head,
                "serial": index.serial,
                "generated_at": index.generated_at,
            },
            "warning": loaded.warning,
            "models": models,
        }))
    }

    pub fn download(&self, model_id: &str) -> Result<ModelDownload, String> {
        let loaded = self.load()?;
        let model = loaded
            .manifest
            .models
            .iter()
            .find(|model| model.id == model_id && model.available())
            .ok_or_else(|| format!("Unknown or unavailable model_id: {model_id}"))?;
        let files = model
            .files
            .iter()
            .map(|file| {
                Ok(DownloadFile {
                    file: store_file(file)?,
                    urls: file.urls()?,
                })
            })
            .collect::<Result<Vec<_>, Error>>()
            .map_err(|error| error.to_string())?;
        Ok(ModelDownload {
            model_id: model.id.clone(),
            version: model.version.clone(),
            catalog_sha256: loaded.catalog.index().sha256.clone(),
            files,
            paths: self.paths.clone(),
        })
    }

    fn load(&self) -> Result<LoadedCatalog, String> {
        let loaded = CatalogStore::at(self.paths.state_dir())
            .load()
            .map_err(|error| error.to_string())?;
        let manifest = bundled_manifest().map_err(|error| error.to_string())?;
        Ok(LoadedCatalog {
            catalog: loaded.catalog,
            warning: loaded.warning,
            manifest,
        })
    }
}

struct LoadedCatalog {
    catalog: SignedCatalog,
    warning: Option<String>,
    manifest: AppManifest,
}

impl ModelDownload {
    pub fn target(&self) -> Value {
        json!({
            "model_id": self.model_id,
            "version": self.version,
            "catalog_sha256": self.catalog_sha256,
            "bytes": self.files.iter().map(|file| file.file.size).sum::<u64>(),
            "sha256": self.files.iter().map(|file| &file.file.sha256).collect::<Vec<_>>(),
        })
    }

    pub fn run(
        self,
        cancel: &AtomicBool,
        report: impl Fn(u64, Option<u64>) -> Result<(), String>,
    ) -> Result<Value, String> {
        self.run_with(
            Downloader::new(
                HttpClient::default(),
                UrlGuard::default(),
                DownloadOptions::default(),
            ),
            cancel,
            report,
        )
    }

    fn run_with(
        self,
        downloader: Downloader,
        cancel: &AtomicBool,
        report: impl Fn(u64, Option<u64>) -> Result<(), String>,
    ) -> Result<Value, String> {
        let store = Store::new(self.paths.models_dir());
        let shared = SharedManifest::new(&self.paths);
        let total = self.files.iter().map(|file| file.file.size).sum::<u64>();
        let mut completed = 0_u64;
        report(0, Some(total))?;
        for file in &self.files {
            if cancel.load(Ordering::Relaxed) {
                return Err("Operation cancelled".into());
            }
            let base = completed;
            downloader
                .download_with_progress(&store, &file.file, &file.urls, |progress| {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    report(
                        base.saturating_add(progress.received).min(total),
                        Some(total),
                    )
                    .map_err(Error::Download)?;
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
            completed = completed.saturating_add(file.file.size);
            report(completed, Some(total))?;
        }
        let mut files = BTreeMap::new();
        for file in &self.files {
            remember_verified_blob(&store, &shared, &file.file, "lumislice", &self.version)
                .map_err(|error| error.to_string())?;
            files.insert(file.file.path.clone(), file.file.clone());
        }
        let path = ViewBuilder::new(&store, "lumislice")
            .materialize(&self.model_id, &files)
            .map_err(|error| error.to_string())?;
        report(total, Some(total))?;
        Ok(json!({
            "model_id": self.model_id,
            "version": self.version,
            "catalog_sha256": self.catalog_sha256,
            "status": "installed",
            "path": path,
            "file_count": self.files.len(),
            "bytes": total,
        }))
    }
}

fn store_file(file: &lumislice_mdl::ModelFile) -> Result<StoreFile, Error> {
    StoreFile::new(&file.path, &file.sha256, file.size)
}

fn blob_status(status: BlobStatus) -> &'static str {
    match status {
        BlobStatus::Ready => "ready",
        BlobStatus::Verified => "verified",
        BlobStatus::Missing => "missing",
        BlobStatus::Corrupt => "corrupt",
    }
}

fn catalog_origin(origin: CatalogOrigin) -> &'static str {
    match origin {
        CatalogOrigin::Bundled => "bundled",
        CatalogOrigin::Cache => "cache",
        CatalogOrigin::Remote => "remote",
        CatalogOrigin::Local => "local",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_catalog_lists_application_models_and_install_plans() {
        let directory = tempfile::tempdir().unwrap();
        let store = ModelStore::with_models(
            directory.path().join("home"),
            directory.path().join("models"),
        );
        let listed = store.list().unwrap();
        assert_eq!(listed["catalog"]["origin"], "bundled");
        assert!(listed["catalog"]["sha256"].as_str().is_some());
        let models = listed["models"].as_array().unwrap();
        assert!(models.iter().any(|model| model["model_id"] == "triposg"));
        assert!(models.iter().all(|model| model["installed"] == false));

        let plan = store.download("triposg").unwrap();
        assert_eq!(plan.target()["model_id"], "triposg");
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].file.path, "TripoSG-1.5B-Q8_0.gguf");
        assert!(store.download("not-a-model").is_err());
    }

    #[test]
    fn download_verifies_bytes_publishes_a_view_and_records_the_reference() {
        use std::io::{Read, Write};
        use std::time::Duration;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let bytes = b"verified model bytes";
        let server_bytes = bytes.to_vec();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                server_bytes.len()
            )
            .unwrap();
            socket.write_all(&server_bytes).unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let file = StoreFile::new(
            "weights.bin",
            lumislice_mdl::util::sha256_bytes(bytes),
            bytes.len() as u64,
        )
        .unwrap();
        let download = ModelDownload {
            model_id: "test-model".into(),
            version: "test-version".into(),
            catalog_sha256: "signed-catalog".into(),
            files: vec![DownloadFile {
                file,
                urls: vec![format!("http://{address}/weights.bin")],
            }],
            paths: SuitePaths::with_models(
                directory.path().join("home"),
                directory.path().join("models"),
            ),
        };
        let downloader = Downloader::new(
            HttpClient::new(Duration::from_secs(2)),
            UrlGuard::loopback().allow_http_for_testing(true),
            DownloadOptions {
                retries_per_mirror: 1,
                ..DownloadOptions::default()
            },
        );
        let result = download
            .run_with(downloader, &AtomicBool::new(false), |_, _| Ok(()))
            .unwrap();
        assert_eq!(result["status"], "installed");
        let installed = PathBuf::from(result["path"].as_str().unwrap()).join("weights.bin");
        assert_eq!(std::fs::read(installed).unwrap(), bytes);
        let shared = SharedManifest::new(&SuitePaths::with_models(
            directory.path().join("home"),
            directory.path().join("models"),
        ));
        assert_eq!(shared.load().unwrap().components.len(), 1);
        server.join().unwrap();
    }
}
