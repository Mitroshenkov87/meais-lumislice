use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use lumislice_mdl::download::{DownloadOptions, Downloader, HttpClient, UrlGuard};
use lumislice_mdl::manifest::{AppManifest, Descriptor};
use lumislice_mdl::paths::{models_dir, SuitePaths};
use lumislice_mdl::state::{
    adopt_verified, remember_verified_blob, worker_lock, QueueJob, QueueState, QueueStore,
    SharedManifest, Status, StatusStore,
};
use lumislice_mdl::store::{BlobStatus, Store, StoreFile};
use lumislice_mdl::trust::{
    verify_detached, BundledIndex, DescriptorCache, IndexEntry, IndexPin, IndexSource,
};
use lumislice_mdl::util::{sha256_bytes, FileLock};
use lumislice_mdl::view::{file_set_digest, ViewBuilder, ViewStatus, VIEW_MARKER};
use lumislice_mdl::{Error, VramTier};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tempfile::TempDir;

fn temp_dir() -> TempDir {
    tempfile::Builder::new()
        .prefix("lumislice-mdl-")
        .tempdir()
        .unwrap()
}

const PUBLIC_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

fn public_pem(key: &SigningKey) -> Vec<u8> {
    let der = [&PUBLIC_PREFIX[..], key.verifying_key().as_bytes()].concat();
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    format!("-----BEGIN PUBLIC KEY-----\n{body}\n-----END PUBLIC KEY-----\n").into_bytes()
}

fn index_body(serial: Option<u64>, generated_at: Option<&str>) -> Vec<u8> {
    let serial = serial
        .map(|value| format!(r#""serial":{value},"#))
        .unwrap_or_default();
    let generated = generated_at
        .map(|value| format!(r#""generated_at":"{value}","#))
        .unwrap_or_default();
    format!(r#"{{"head":"abcdef1",{serial}{generated}"models":[{{"id":"painter","repo":"org/painter","revision":"abc","sha256":"{}"}}]}}"#, "ab".repeat(32)).into_bytes()
}

fn bundle() -> (SigningKey, BundledIndex) {
    let key = SigningKey::from_bytes(&[7; 32]);
    let raw = index_body(Some(10), Some("2026-10-18T00:00:00Z"));
    let signature = key.sign(&raw);
    let pin = IndexPin {
        head: "abcdef1".into(),
        serial: 10,
        generated_at: "2026-10-18T00:00:00Z".into(),
        sha256: sha256_bytes(&raw),
    };
    let bundled = BundledIndex::new(
        &raw,
        signature.to_bytes().as_slice(),
        &[key.verifying_key()],
        pin,
    )
    .unwrap();
    (key, bundled)
}

fn descriptor_bytes(id: &str, digest: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "schema": "meais-model/1",
        "id": id,
        "display_name": "Painter",
        "app_ids": ["lumislice"],
        "task": "image",
        "license": "apache-2.0",
        "files": [
            {"path": "weights/full.bin", "size": 4, "sha256": digest},
            {"path": "weights/lite.bin", "size": 4, "sha256": digest}
        ],
        "file_groups": [{"name": "lite", "paths": ["weights/lite.bin"]}],
        "mirrors": [{"kind": "hf", "ref": "org/painter", "revision": "abc"}],
        "tier": {"min_vram_gib": 8, "recommended_vram_gib": 16, "gpu_min_cc": 7.5},
        "runtime": {"engine": "diffusers", "version_req": ">=0.30"},
        "base_model": "",
        "card_url": "",
        "flags": [],
        "on_demand": false,
        "build": {"forge_version": "1", "tag": "v1", "date": "2026-10-18"}
    }))
    .unwrap()
}

#[test]
fn bundled_suite_snapshot_verifies_offline() {
    let bundled = lumislice_mdl::trust::bundled_suite_index().unwrap();
    assert_eq!(bundled.index().serial, Some(16));
    assert_eq!(
        bundled.index().head,
        "15edeab0f7a874c27d2b38ef6ecb69106ff94df8"
    );
    assert_eq!(bundled.index().entries.len(), 30);
    assert_eq!(
        bundled.index().sha256,
        "6dc2a8bd79eca0b1629fb5eb58041aec34db2f01a6a6535ea887b64f02fc9128"
    );
    assert_eq!(lumislice_mdl::trust::suite_public_keys().unwrap().len(), 1);
}

#[test]
fn detached_signatures_cover_exact_bytes_and_staleness_uses_serial_first() {
    let (key, bundled) = bundle();
    let keys = lumislice_mdl::trust::parse_public_keys_pem(&public_pem(&key)).unwrap();
    let newer = index_body(Some(11), Some("2020-01-01T00:00:00Z"));
    let signature = key.sign(&newer);
    let encoded = base64::engine::general_purpose::STANDARD.encode(signature.to_bytes());
    let accepted = bundled
        .accept_remote(&newer, encoded.as_bytes(), &keys)
        .unwrap();
    assert_eq!(accepted.source, IndexSource::Remote);
    assert!(verify_detached(
        &newer,
        signature.to_bytes().as_slice(),
        &keys
    ));

    let mut changed = newer.clone();
    changed.push(b' ');
    assert!(!verify_detached(
        &changed,
        signature.to_bytes().as_slice(),
        &keys
    ));
    assert!(bundled
        .accept_remote(&changed, signature.to_bytes().as_slice(), &keys)
        .is_err());

    let older = index_body(Some(9), Some("2027-01-01T00:00:00Z"));
    let older_sig = key.sign(&older);
    let reason = bundled
        .accept_remote(&older, older_sig.to_bytes().as_slice(), &keys)
        .unwrap_err();
    assert!(reason.contains("older than bundled pin"));

    let undated = index_body(None, Some("2020-01-01T00:00:00Z"));
    let undated_sig = key.sign(&undated);
    assert!(bundled
        .accept_remote(&undated, undated_sig.to_bytes().as_slice(), &keys)
        .unwrap_err()
        .contains("generated_at"));
    let missing = bundled.fallback("remote index signature is missing");
    assert_eq!(missing.source, IndexSource::Bundled);
    assert_eq!(missing.serial, Some(10));
}

#[test]
fn descriptor_cache_verifies_descriptor_not_weight_bytes() {
    let temp = temp_dir();
    let descriptor = descriptor_bytes("painter", &"cd".repeat(32));
    let entry = IndexEntry {
        id: "painter".into(),
        repo: "org/painter".into(),
        revision: "abc".into(),
        sha256: sha256_bytes(&descriptor),
        size: Some(descriptor.len() as u64),
        note: String::new(),
        license: String::new(),
        default: false,
        optional: false,
    };
    let cache = DescriptorCache::at(temp.path());
    cache.put(&entry, &descriptor).unwrap();
    assert!(cache
        .path(&entry)
        .ends_with(format!("{}.json", entry.sha256)));
    assert_eq!(cache.read(&entry).unwrap().unwrap().1, descriptor);

    let mut wrong = entry.clone();
    wrong.size = Some(999);
    assert!(matches!(
        cache.put(&wrong, &descriptor),
        Err(Error::SizeMismatch { .. })
    ));
    let mut corrupt = descriptor.clone();
    corrupt[0] = b' ';
    assert!(cache.put(&entry, &corrupt).is_err());
}

#[test]
fn schema1_and_strict_app_manifests_validate_paths_and_file_groups() {
    let digest = "ab".repeat(32);
    let legacy = serde_json::to_vec(&json!({
        "schema": 1, "app": "lumislice", "models": [{
            "id": "weights", "version": "1", "vram_tier": "any", "label": "Weights",
            "purpose": "Reconstruction", "group": "generate", "optional": true,
            "files": [{"path": "weights/model.bin", "size": 4, "sha256": digest,
                "mirrors": [{"source": "url", "url": "https://example.invalid/model.bin"}]}]
        }]
    }))
    .unwrap();
    let manifest = AppManifest::from_slice(&legacy, &BTreeMap::new()).unwrap();
    assert!(manifest.models_for_tier(VramTier::Gb8, None).is_empty());
    assert_eq!(
        manifest
            .models_for_tier(VramTier::Gb8, Some(&["weights".into()]))
            .len(),
        1
    );
    assert_eq!(manifest.models[0].label, "Weights");

    for path in [
        "../x",
        "/tmp/x",
        "nested/../../x",
        "C:foo",
        "nested/C:foo",
        "nested\\x",
        "meais-model.json",
        // Read-compat: old descriptor file name stays reserved.
        "voxprint-model.json",
    ] {
        let value = json!({"schema": 1, "app": "lumislice", "models": [{"id": "x", "files": [{"path": path, "size": 1, "sha256": digest, "mirrors": [{"source": "url", "url": "https://example.invalid/x"}]}]}]});
        assert!(
            AppManifest::from_slice(&serde_json::to_vec(&value).unwrap(), &BTreeMap::new())
                .is_err(),
            "accepted {path}"
        );
    }

    let descriptor = Descriptor::from_slice(&descriptor_bytes("painter", &digest)).unwrap();
    let descriptors = BTreeMap::from([("painter".into(), descriptor)]);
    let strict = serde_json::to_vec(&json!({
        "schema": "meais-app-models/1", "app_id": "lumislice",
        "tiers": {"16gb": [{"id": "painter", "files": ["*full*"], "file_groups": ["lite"], "label": "Both"}]},
        "runtimes": [], "optional": []
    })).unwrap();
    let parsed = AppManifest::from_slice(&strict, &descriptors).unwrap();
    assert_eq!(parsed.models[0].files.len(), 2);
    assert_eq!(parsed.models[0].vram_tier, VramTier::Gb16);
    assert_eq!(parsed.models[0].label, "Both");

    let unknown = serde_json::to_vec(&json!({
        "schema": "meais-app-models/1", "app_id": "lumislice", "tiers": {"8gb": ["painter"]},
        "runtimes": [], "optional": [], "mystery": true
    }))
    .unwrap();
    assert!(AppManifest::from_slice(&unknown, &descriptors).is_err());
}

fn store_file(path: &str, payload: &[u8]) -> StoreFile {
    StoreFile::new(path, sha256_bytes(payload), payload.len() as u64).unwrap()
}

#[test]
fn shared_blobs_adoption_views_and_refs_are_deduplicated() {
    let temp = temp_dir();
    let models = temp.path().join("models");
    let store = Store::new(&models);
    let payload = b"verified-weight-bytes";
    let first = store_file("transformer/weights.bin", payload);
    let second = store_file("other/copy.bin", payload);
    let paths = SuitePaths::with_models(temp.path().join("home"), &models);
    let shared = SharedManifest::new(&paths);

    fs::create_dir_all(store.blobs_dir()).unwrap();
    fs::write(store.blob_path(&first.sha256), payload).unwrap();
    assert_eq!(
        remember_verified_blob(&store, &shared, &first, "lumislice", "1").unwrap(),
        BlobStatus::Verified
    );
    assert_eq!(
        remember_verified_blob(&store, &shared, &second, "other-app", "1").unwrap(),
        BlobStatus::Ready
    );
    assert_eq!(
        fs::read_to_string(store.marker_path(&first.sha256)).unwrap(),
        format!("{}\n", first.sha256)
    );

    let other_payload = b"adopted-weight";
    let adopted_file = store_file("adopted.bin", other_payload);
    let source = temp.path().join("drop/adopted.bin");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, other_payload).unwrap();
    adopt_verified(&store, &shared, &adopted_file, &source, "lumislice", "1").unwrap();
    assert_eq!(fs::read(&source).unwrap(), other_payload);
    assert_eq!(
        store.verify_or_reuse(&adopted_file).unwrap(),
        BlobStatus::Ready
    );

    let document = shared.load().unwrap();
    assert_eq!(document.components.len(), 2);
    assert!(document
        .components
        .values()
        .all(|component| component.refs.contains(&"lumislice".into())));
    let refs: BTreeSet<_> = document.components[&first.component_id()]
        .refs
        .iter()
        .cloned()
        .collect();
    assert_eq!(
        refs,
        BTreeSet::from(["lumislice".into(), "other-app".into()])
    );

    let files = BTreeMap::from([(first.path.clone(), first.clone())]);
    let views = ViewBuilder::new(&store, "lumislice");
    let view = views.materialize("painter", &files).unwrap();
    assert_eq!(
        file_set_digest(&BTreeMap::from([(
            first.path.clone(),
            first.sha256.clone()
        )])),
        view.file_name().unwrap().to_string_lossy()[8..]
    );
    assert_eq!(views.inspect("painter", &files).unwrap(), ViewStatus::Ok);
    assert!(fs::symlink_metadata(view.join(&first.path))
        .unwrap()
        .file_type()
        .is_file());
    assert!(!fs::symlink_metadata(view.join(&first.path))
        .unwrap()
        .file_type()
        .is_symlink());
    let marker: Value = serde_json::from_slice(&fs::read(view.join(VIEW_MARKER)).unwrap()).unwrap();
    assert_eq!(marker["schema"], 1);

    let bad = store_file("bad.bin", b"bad");
    let mut conflicting = bad.clone();
    conflicting.sha256 = first.sha256.clone();
    assert!(matches!(
        Store::check_plan(&[first.clone(), conflicting]),
        Err(Error::ConflictingSize { .. })
    ));
    let _ = bad;
}

#[cfg(unix)]
#[test]
fn symlinked_blobs_sources_and_views_are_refused() {
    use std::os::unix::fs::symlink;
    let temp = temp_dir();
    let store = Store::new(temp.path().join("models"));
    let payload = b"not-a-link";
    let file = store_file("weights.bin", payload);
    let source = temp.path().join("source.bin");
    fs::write(&source, payload).unwrap();
    fs::create_dir_all(store.blobs_dir()).unwrap();
    symlink(&source, store.blob_path(&file.sha256)).unwrap();
    fs::write(
        store.marker_path(&file.sha256),
        format!("{}\n", file.sha256),
    )
    .unwrap();
    assert!(!store.blob_ready(&file));
    assert_eq!(store.verify_or_reuse(&file).unwrap(), BlobStatus::Corrupt);
    assert!(store.adopt(&file, &source).is_ok());
    assert!(!fs::symlink_metadata(store.blob_path(&file.sha256))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read(&source).unwrap(), payload);

    symlink(&source, temp.path().join("source-link.bin")).unwrap();
    assert!(store
        .adopt(&file, temp.path().join("source-link.bin").as_path())
        .is_err());

    let files = BTreeMap::from([(file.path.clone(), file.clone())]);
    let views = ViewBuilder::new(&store, "lumislice");
    let view = views.materialize("painter", &files).unwrap();
    fs::remove_dir_all(&view).unwrap();
    symlink(store.blobs_dir(), &view).unwrap();
    assert!(views.materialize("painter", &files).is_err());
    assert_eq!(fs::read(&source).unwrap(), payload);
}

#[test]
fn queue_status_and_shared_manifest_updates_are_atomic_and_locked() {
    let temp = temp_dir();
    let queue = QueueStore::at(temp.path().join("state/mdl-queue.json"));
    let queue = Arc::new(queue);
    let mut threads = Vec::new();
    for number in 0..8 {
        let queue = Arc::clone(&queue);
        threads.push(thread::spawn(move || {
            let job =
                QueueJob::new("lumislice", Some(vec![format!("model-{number}")]), vec![]).unwrap();
            queue.enqueue(job).unwrap();
        }));
    }
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(queue.load().unwrap().len(), 8);
    let ids: Vec<_> = queue
        .load()
        .unwrap()
        .into_iter()
        .map(|job| job.id)
        .collect();
    queue.set_states(&ids, QueueState::Done, "").unwrap();
    assert!(queue
        .load()
        .unwrap()
        .iter()
        .all(|job| job.state == QueueState::Done));

    let status_path = temp.path().join("state/mdl-status.json");
    let statuses = StatusStore::at(&status_path);
    let mut status = Status::default();
    status.extra.insert("vendor".into(), json!({"keep": true}));
    statuses.save(&status).unwrap();
    let raw: Value = serde_json::from_slice(&fs::read(&status_path).unwrap()).unwrap();
    assert_eq!(raw["schema"], 1);
    assert_eq!(raw["ready"], false);
    assert_eq!(raw["vendor"]["keep"], true);
    assert!(statuses.load().unwrap().extra.contains_key("vendor"));

    let paths = SuitePaths::with_models(temp.path(), temp.path().join("models"));
    let lock = worker_lock(&paths).unwrap();
    assert!(matches!(worker_lock(&paths), Err(Error::LockTimeout(_))));
    drop(lock);

    let contended = temp.path().join("lock");
    let first = FileLock::acquire(&contended, Duration::ZERO).unwrap();
    let second_path = contended.clone();
    let waiter =
        thread::spawn(move || FileLock::acquire(&second_path, Duration::from_secs(2)).unwrap());
    thread::sleep(Duration::from_millis(50));
    assert!(!waiter.is_finished());
    drop(first);
    waiter.join().unwrap();
}

#[test]
fn shared_manifest_concurrent_writers_preserve_components_and_unknown_keys() {
    let temp = temp_dir();
    let models = temp.path().join("models");
    let manifest_path = temp.path().join("shared/manifest.json");
    fs::create_dir_all(manifest_path.parent().unwrap()).unwrap();
    fs::write(
        &manifest_path,
        serde_json::to_vec(&json!({"schema": 1, "components": {}, "vendor": "keep"})).unwrap(),
    )
    .unwrap();
    let shared = Arc::new(SharedManifest::at(&manifest_path, &models, temp.path()));
    let mut threads = Vec::new();
    for byte in *b"ab" {
        let shared = Arc::clone(&shared);
        threads.push(thread::spawn(move || {
            let file = store_file(&format!("{byte}.bin"), &[byte]);
            shared.add_model_ref(&file, "lumislice", "1").unwrap();
        }));
    }
    for thread in threads {
        thread.join().unwrap();
    }
    let document = shared.load().unwrap();
    assert_eq!(document.components.len(), 2);
    assert_eq!(document.extra["vendor"], "keep");
}

#[derive(Clone, Debug)]
struct Request {
    path: String,
    headers: BTreeMap<String, String>,
}

#[derive(Clone)]
struct Response {
    status: u16,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl Response {
    fn new(status: u16, body: &[u8]) -> Self {
        Self {
            status,
            body: body.into(),
            headers: vec![],
        }
    }
    fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

struct Server {
    root: String,
    requests: Arc<Mutex<Vec<Request>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn start(count: usize, handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let handler = Arc::new(handler);
        let thread = thread::spawn(move || {
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0_u8; 4096];
                while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = stream.read(&mut buffer).unwrap();
                    if read == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..read]);
                }
                let text = String::from_utf8_lossy(&bytes);
                let mut lines = text.split("\r\n");
                let first = lines.next().unwrap();
                let path = first.split_whitespace().nth(1).unwrap().to_string();
                let headers = lines
                    .filter_map(|line| line.split_once(':'))
                    .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().into()))
                    .collect();
                let request = Request { path, headers };
                captured.lock().unwrap().push(request.clone());
                let response = handler(&request);
                let reason = match response.status {
                    200 => "OK",
                    206 => "Partial Content",
                    302 => "Found",
                    404 => "Not Found",
                    _ => "Response",
                };
                let mut head = format!(
                    "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    response.status,
                    reason,
                    response.body.len()
                );
                for (name, value) in response.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&response.body).unwrap();
                stream.flush().unwrap();
            }
        });
        Self {
            root: format!("http://{address}"),
            requests,
            thread: Some(thread),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.root)
    }
    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn downloader() -> Downloader {
    Downloader::new(
        HttpClient::new(Duration::from_secs(5)),
        UrlGuard::loopback(),
        DownloadOptions {
            retries_per_mirror: 1,
            segment_threshold: u64::MAX,
            ..DownloadOptions::default()
        },
    )
}

fn range_bounds(request: &Request) -> Option<(u64, Option<u64>)> {
    let value = request.headers.get("range")?.strip_prefix("bytes=")?;
    let (start, end) = value.split_once('-')?;
    Some((
        start.parse().unwrap(),
        if end.is_empty() {
            None
        } else {
            Some(end.parse().unwrap())
        },
    ))
}

#[test]
fn http_resume_appends_only_on_206_and_publishes_verified_blob() {
    let payload: Vec<u8> = (0..=255).collect();
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    fs::create_dir_all(store.blobs_dir()).unwrap();
    fs::write(store.partial_path(&file.sha256), &payload[..32]).unwrap();
    let body = payload.clone();
    let server = Server::start(1, move |request| {
        let (start, end) = range_bounds(request).unwrap();
        assert_eq!(start, 32);
        assert_eq!(end, None);
        Response::new(206, &body[32..]).header(
            "Content-Range",
            &format!("bytes 32-{}/{}", body.len() - 1, body.len()),
        )
    });
    downloader()
        .download(&store, &file, &[server.url("/weights")])
        .unwrap();
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);
    assert_eq!(server.requests()[0].headers["range"], "bytes=32-");
    assert!(store.blob_ready(&file));
}

#[test]
fn http_ignored_range_restarts_instead_of_appending() {
    let payload: Vec<u8> = (0..100).collect();
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    fs::create_dir_all(store.blobs_dir()).unwrap();
    fs::write(store.partial_path(&file.sha256), &payload[..40]).unwrap();
    let body = payload.clone();
    let server = Server::start(1, move |_| Response::new(200, &body));
    downloader()
        .download(&store, &file, &[server.url("/weights")])
        .unwrap();
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn http_hash_mismatch_deletes_partial_and_tries_another_mirror() {
    let payload = b"correct-model-bytes".to_vec();
    let wrong = b"wrong-model-bytes!!".to_vec();
    assert_eq!(payload.len(), wrong.len());
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    let good = payload.clone();
    let server = Server::start(2, move |request| {
        if request.path == "/bad" {
            Response::new(200, &wrong)
        } else {
            Response::new(200, &good)
        }
    });
    downloader()
        .download(&store, &file, &[server.url("/bad"), server.url("/good")])
        .unwrap();
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn http_complete_but_corrupt_partial_is_restarted_on_the_same_mirror() {
    let payload = b"known-good-payload".to_vec();
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    fs::create_dir_all(store.blobs_dir()).unwrap();
    fs::write(store.partial_path(&file.sha256), vec![b'x'; payload.len()]).unwrap();
    let body = payload.clone();
    let server = Server::start(1, move |_| Response::new(200, &body));
    downloader()
        .download(&store, &file, &[server.url("/weights")])
        .unwrap();
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);
}

#[test]
fn http_oversized_partial_and_corrupt_final_blob_are_replaced() {
    let payload = b"short".to_vec();
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    fs::create_dir_all(store.blobs_dir()).unwrap();
    fs::write(
        store.partial_path(&file.sha256),
        b"this partial is too large",
    )
    .unwrap();
    fs::write(store.blob_path(&file.sha256), b"xxxxx").unwrap();
    let body = payload.clone();
    let server = Server::start(1, move |_| Response::new(200, &body));
    downloader()
        .download(&store, &file, &[server.url("/weights")])
        .unwrap();
    assert!(!server.requests()[0].headers.contains_key("range"));
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);
}

#[test]
fn http_redirects_are_followed_and_every_target_is_revalidated() {
    let payload = b"redirected".to_vec();
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    let body = payload.clone();
    let server = Server::start(2, move |request| {
        if request.path == "/go" {
            Response::new(302, b"").header("Location", "/final")
        } else {
            Response::new(200, &body)
        }
    });
    downloader()
        .download(&store, &file, &[server.url("/go")])
        .unwrap();
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);

    let denied = Server::start(1, |_| {
        Response::new(302, b"").header("Location", "https://example.com/private")
    });
    let error = downloader().download(&store, &file, &[denied.url("/go")]);
    assert!(error.is_ok(), "a verified blob should be reused");
    let other = store_file("other.bin", b"other");
    let error = downloader()
        .download(&store, &other, &[denied.url("/go")])
        .unwrap_err();
    assert!(matches!(error, Error::UnsafeUrl(_)));
}

#[test]
fn http_segment_layout_resumes_finished_parts_and_cleans_up() {
    let payload: Vec<u8> = (0..1000).map(|n| (n % 251) as u8).collect();
    let file = store_file("weights.bin", &payload);
    let temp = temp_dir();
    let store = Store::new(temp.path());
    let partial = store.partial_path(&file.sha256);
    let parts = partial.with_file_name(format!(
        "{}.parts",
        partial.file_name().unwrap().to_string_lossy()
    ));
    fs::create_dir_all(&parts).unwrap();
    fs::write(parts.join("layout"), r#"{"segments":4}"#).unwrap();
    fs::write(parts.join("0000"), &payload[..250]).unwrap();
    let body = payload.clone();
    let server = Server::start(3, move |request| {
        let (start, end) = range_bounds(request).unwrap();
        let end = end.unwrap();
        Response::new(206, &body[start as usize..=end as usize]).header(
            "Content-Range",
            &format!("bytes {start}-{end}/{}", body.len()),
        )
    });
    let downloader = Downloader::new(
        HttpClient::new(Duration::from_secs(5)),
        UrlGuard::loopback(),
        DownloadOptions {
            retries_per_mirror: 1,
            segment_threshold: 1,
            segments: 4,
            ..DownloadOptions::default()
        },
    );
    downloader
        .download(&store, &file, &[server.url("/weights")])
        .unwrap();
    assert_eq!(fs::read(store.blob_path(&file.sha256)).unwrap(), payload);
    assert!(!parts.exists());
    let starts: BTreeSet<_> = server
        .requests()
        .iter()
        .map(|request| range_bounds(request).unwrap().0)
        .collect();
    assert_eq!(starts, BTreeSet::from([250, 500, 750]));
}

#[test]
fn production_url_policy_rejects_http_credentials_and_private_addresses() {
    let guard = UrlGuard::default();
    assert!(guard
        .check("http://huggingface.co/org/model/resolve/main/x")
        .is_err());
    assert!(guard.check("https://user:secret@huggingface.co/x").is_err());
    assert!(guard.check("https://example.com/x").is_err());
    let private = UrlGuard::default().with_extra_host("127.0.0.1");
    assert!(private.check("https://127.0.0.1/x").is_err());
}

struct EnvRestore(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl EnvRestore {
    fn new(names: &[&'static str]) -> Self {
        Self(
            names
                .iter()
                .map(|name| (*name, std::env::var_os(name)))
                .collect(),
        )
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        for (name, value) in self.0.drain(..) {
            if let Some(value) = value {
                std::env::set_var(name, value);
            } else {
                std::env::remove_var(name);
            }
        }
    }
}

#[test]
fn models_path_precedence_skips_relative_values() {
    let _restore = EnvRestore::new(&["MEAIS_HOME", "MEAIS_MODELS_DIR"]);
    let temp = temp_dir();
    let home = temp.path().join("home");
    let state = home.join("state");
    fs::create_dir_all(&state).unwrap();
    std::env::set_var("MEAIS_HOME", &home);
    std::env::remove_var("MEAIS_MODELS_DIR");
    assert_eq!(SuitePaths::discover().unwrap().home(), home);

    let configured = temp.path().join("configured");
    fs::write(
        state.join("suite.json"),
        serde_json::to_vec(&json!({"models_dir": configured})).unwrap(),
    )
    .unwrap();
    let legacy = temp.path().join("legacy");
    fs::write(
        state.join("models_dir.txt"),
        format!("\n{}\n", legacy.display()),
    )
    .unwrap();
    assert_eq!(models_dir(&home), configured);
    fs::remove_file(state.join("suite.json")).unwrap();
    assert_eq!(models_dir(&home), legacy);
    fs::write(state.join("models_dir.txt"), "relative/models\n").unwrap();
    assert_eq!(models_dir(&home), home.join("models"));
    let environment = temp.path().join("environment");
    std::env::set_var("MEAIS_MODELS_DIR", &environment);
    assert_eq!(models_dir(&home), environment);
    std::env::set_var("MEAIS_MODELS_DIR", "relative/models");
    assert_eq!(models_dir(&home), home.join("models"));
}

#[test]
fn view_digest_matches_sorted_tab_lines_without_trailing_lf() {
    let files = BTreeMap::from([
        ("b.bin".into(), "b".repeat(64)),
        ("a.bin".into(), "a".repeat(64)),
    ]);
    let listing = format!("a.bin\t{}\nb.bin\t{}", "a".repeat(64), "b".repeat(64));
    assert_eq!(
        file_set_digest(&files),
        hex::encode(Sha256::digest(listing.as_bytes()))[..12]
    );
}

#[test]
fn view_rejects_traversal_before_creating_an_escape() {
    let temp = temp_dir();
    let store = Store::new(temp.path().join("models"));
    let payload = b"safe";
    let mut file = store_file("weights.bin", payload);
    fs::create_dir_all(store.blobs_dir()).unwrap();
    fs::write(store.blob_path(&file.sha256), payload).unwrap();
    store.mark_verified(&file.sha256).unwrap();
    file.path = "../escape.bin".into();
    let files = BTreeMap::from([("../escape.bin".into(), file)]);
    assert!(ViewBuilder::new(&store, "lumislice")
        .materialize("painter", &files)
        .is_err());
    assert!(!temp
        .path()
        .join("models/views/lumislice/escape.bin")
        .exists());
}

#[test]
fn old_schema_names_are_still_read() {
    let digest = "ab".repeat(32);
    // Read-compat: descriptors and app manifests with the old schema names.
    let mut descriptor: Value =
        serde_json::from_slice(&descriptor_bytes("painter", &digest)).unwrap();
    descriptor["schema"] = json!("voxprint-model/1");
    let descriptor = Descriptor::from_slice(&serde_json::to_vec(&descriptor).unwrap()).unwrap();
    let descriptors = BTreeMap::from([("painter".into(), descriptor)]);
    let strict = serde_json::to_vec(&json!({
        "schema": "voxprint-app-models/1", "app_id": "lumislice",
        "tiers": {"8gb": ["painter"]},
        "runtimes": [], "optional": []
    }))
    .unwrap();
    let parsed = AppManifest::from_slice(&strict, &descriptors).unwrap();
    assert_eq!(parsed.models.len(), 1);

    let mut unknown: Value = serde_json::from_slice(&descriptor_bytes("painter", &digest)).unwrap();
    unknown["schema"] = json!("other-model/1");
    assert!(Descriptor::from_slice(&serde_json::to_vec(&unknown).unwrap()).is_err());
}
