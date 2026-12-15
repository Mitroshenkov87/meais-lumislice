use crate::download::{HttpClient, UrlGuard};
use crate::manifest::Descriptor;
use crate::paths::SuitePaths;
use crate::util::{atomic_write, normalized_sha256, sha256_bytes, valid_id};
use crate::{Error, Result};
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

const PUBLIC_KEY_DER_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

pub const SUITE_PUBLIC_KEYS_PEM: &[u8] = include_bytes!("../data/index-public.pem");
pub const BUNDLED_INDEX_JSON: &[u8] = include_bytes!("../data/model-index.json");
pub const BUNDLED_INDEX_SIGNATURE: &[u8] = include_bytes!("../data/model-index.json.sig");
const BUNDLED_INDEX_PIN: &[u8] = include_bytes!("../data/model-index.pin.json");

pub fn suite_public_keys() -> Result<Vec<VerifyingKey>> {
    parse_public_keys_pem(SUITE_PUBLIC_KEYS_PEM)
}

pub fn bundled_suite_index() -> Result<BundledIndex> {
    let pin: IndexPin = serde_json::from_slice(BUNDLED_INDEX_PIN)
        .map_err(|e| Error::Index(format!("bundled index pin is invalid: {e}")))?;
    BundledIndex::new(
        BUNDLED_INDEX_JSON,
        BUNDLED_INDEX_SIGNATURE,
        &suite_public_keys()?,
        pin,
    )
}

pub fn parse_public_keys_pem(bytes: &[u8]) -> Result<Vec<VerifyingKey>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::Index("public key PEM is not UTF-8".into()))?;
    let mut keys = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN PUBLIC KEY-----") {
        rest = &rest[start + "-----BEGIN PUBLIC KEY-----".len()..];
        let end = rest
            .find("-----END PUBLIC KEY-----")
            .ok_or_else(|| Error::Index("public key PEM is truncated".into()))?;
        let body: String = rest[..end].chars().filter(|c| !c.is_whitespace()).collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(body)
            .map_err(|_| Error::Index("public key PEM is not base64".into()))?;
        keys.push(parse_public_key_der(&der)?);
        rest = &rest[end + "-----END PUBLIC KEY-----".len()..];
    }
    if keys.is_empty() {
        return Err(Error::Index("public key PEM is empty".into()));
    }
    Ok(keys)
}

fn parse_public_key_der(der: &[u8]) -> Result<VerifyingKey> {
    let raw = der
        .strip_prefix(&PUBLIC_KEY_DER_PREFIX)
        .filter(|raw| raw.len() == 32)
        .ok_or_else(|| Error::Index("public key is not an Ed25519 SPKI key".into()))?;
    let bytes: [u8; 32] = raw
        .try_into()
        .map_err(|_| Error::Index("Ed25519 key must be 32 bytes".into()))?;
    VerifyingKey::from_bytes(&bytes).map_err(|e| Error::Index(e.to_string()))
}

pub fn verify_detached(payload: &[u8], detached: &[u8], keys: &[VerifyingKey]) -> bool {
    let Some(raw) = decode_signature(detached) else {
        return false;
    };
    let signature = Signature::from_bytes(&raw);
    keys.iter()
        .any(|key| key.verify(payload, &signature).is_ok())
}

fn decode_signature(detached: &[u8]) -> Option<[u8; 64]> {
    if detached.len() == 64 {
        return detached.try_into().ok();
    }
    let trimmed = trim_ascii(detached);
    if trimmed.len() == 64 {
        return trimmed.try_into().ok();
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .ok()?;
    decoded.try_into().ok()
}

fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
    while bytes.first().is_some_and(u8::is_ascii_whitespace) {
        bytes = &bytes[1..];
    }
    while bytes.last().is_some_and(u8::is_ascii_whitespace) {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexEntry {
    pub id: String,
    pub repo: String,
    pub revision: String,
    pub sha256: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub optional: bool,
}

impl IndexEntry {
    fn validate(&mut self) -> Result<()> {
        if !valid_id(&self.id)
            || self.repo.is_empty()
            || self.repo.split('/').any(|part| part == "..")
            || self.revision.is_empty()
        {
            return Err(Error::Index(format!("invalid index entry {}", self.id)));
        }
        self.sha256 = normalized_sha256(&self.sha256).map_err(|e| Error::Index(e.to_string()))?;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IndexObject {
    #[serde(default)]
    head: String,
    #[serde(default)]
    serial: Option<u64>,
    #[serde(default)]
    generated_at: Option<String>,
    models: Vec<IndexEntry>,
}

#[derive(Clone, Debug)]
pub struct SuiteIndex {
    pub entries: Vec<IndexEntry>,
    pub head: String,
    pub serial: Option<u64>,
    pub generated_at: Option<String>,
    pub sha256: String,
    pub source: IndexSource,
    pub fallback: String,
}

impl SuiteIndex {
    pub fn get(&self, id: &str) -> Option<&IndexEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndexSource {
    Remote,
    Bundled,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexPin {
    pub head: String,
    pub serial: u64,
    pub generated_at: String,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct BundledIndex {
    index: SuiteIndex,
    pin: IndexPin,
    pin_epoch: i64,
}

impl BundledIndex {
    pub fn new(raw: &[u8], signature: &[u8], keys: &[VerifyingKey], pin: IndexPin) -> Result<Self> {
        if !verify_detached(raw, signature, keys) {
            return Err(Error::Index("bundled index signature is invalid".into()));
        }
        let expected = normalized_sha256(&pin.sha256).map_err(|e| Error::Index(e.to_string()))?;
        if sha256_bytes(raw) != expected {
            return Err(Error::Index(
                "bundled index does not match its pinned SHA-256".into(),
            ));
        }
        let pin_epoch = parse_timestamp(&pin.generated_at)?;
        let mut index = parse_index(raw)?;
        if index.serial != Some(pin.serial)
            || index.generated_at.as_deref() != Some(pin.generated_at.as_str())
        {
            return Err(Error::Index(
                "bundled index metadata does not match its pin".into(),
            ));
        }
        index.head = pin.head.clone();
        index.source = IndexSource::Bundled;
        Ok(Self {
            index,
            pin,
            pin_epoch,
        })
    }

    pub fn index(&self) -> &SuiteIndex {
        &self.index
    }

    pub fn accept_remote(
        &self,
        raw: &[u8],
        signature: &[u8],
        keys: &[VerifyingKey],
    ) -> std::result::Result<SuiteIndex, String> {
        if signature.is_empty() {
            return Err("remote index signature is missing".into());
        }
        if keys.is_empty() || !verify_detached(raw, signature, keys) {
            return Err("remote index signature is invalid".into());
        }
        let mut index = parse_index(raw).map_err(|e| format!("remote index rejected: {e}"))?;
        if let Some(serial) = index.serial {
            if serial < self.pin.serial {
                return Err(format!(
                    "remote index serial {serial} is older than bundled pin {}",
                    self.pin.serial
                ));
            }
        } else if let Some(timestamp) = &index.generated_at {
            let epoch = parse_timestamp(timestamp).map_err(|e| e.to_string())?;
            if epoch < self.pin_epoch {
                return Err(format!(
                    "remote index generated_at {timestamp} is older than bundled pin {}",
                    self.pin.generated_at
                ));
            }
        } else {
            return Err("remote index has no serial or generated_at".into());
        }
        index.source = IndexSource::Remote;
        Ok(index)
    }

    pub fn fallback(&self, reason: impl Into<String>) -> SuiteIndex {
        let mut index = self.index.clone();
        index.fallback = reason.into();
        index
    }
}

fn parse_index(raw: &[u8]) -> Result<SuiteIndex> {
    let value: serde_json::Value = serde_json::from_slice(raw)
        .map_err(|e| Error::Index(format!("index is not UTF-8 JSON: {e}")))?;
    let (head, serial, generated_at, mut entries) = if value.is_array() {
        (
            String::new(),
            None,
            None,
            serde_json::from_value::<Vec<IndexEntry>>(value)
                .map_err(|e| Error::Index(e.to_string()))?,
        )
    } else {
        let object: IndexObject =
            serde_json::from_value(value).map_err(|e| Error::Index(e.to_string()))?;
        (
            object.head,
            object.serial,
            object.generated_at,
            object.models,
        )
    };
    if !head.is_empty() && !(7..=64).contains(&head.len())
        || !head.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::Index("index head must be a commit SHA".into()));
    }
    if let Some(timestamp) = &generated_at {
        parse_timestamp(timestamp)?;
    }
    let mut seen = std::collections::BTreeSet::new();
    for entry in &mut entries {
        entry.validate()?;
        if !seen.insert(entry.id.clone()) {
            return Err(Error::Index(format!("duplicate index id {}", entry.id)));
        }
    }
    Ok(SuiteIndex {
        entries,
        head: head.to_ascii_lowercase(),
        serial,
        generated_at,
        sha256: sha256_bytes(raw),
        source: IndexSource::Remote,
        fallback: String::new(),
    })
}

pub fn parse_timestamp(value: &str) -> Result<i64> {
    let value = value.trim();
    if value.len() < 20 {
        return Err(Error::Index(
            "timestamp must be ISO-8601 with a timezone".into(),
        ));
    }
    let year = number(value, 0, 4)?;
    let month = number(value, 5, 7)?;
    let day = number(value, 8, 10)?;
    let hour = number(value, 11, 13)?;
    let minute = number(value, 14, 16)?;
    let second = number(value, 17, 19)?;
    if &value[4..5] != "-"
        || &value[7..8] != "-"
        || &value[10..11] != "T"
        || &value[13..14] != ":"
        || &value[16..17] != ":"
    {
        return Err(Error::Index("timestamp must be ISO-8601".into()));
    }
    let mut cursor = 19;
    if value.as_bytes().get(cursor) == Some(&b'.') {
        cursor += 1;
        let start = cursor;
        while value.as_bytes().get(cursor).is_some_and(u8::is_ascii_digit) {
            cursor += 1;
        }
        if cursor == start {
            return Err(Error::Index("invalid timestamp fraction".into()));
        }
    }
    let offset = match value.as_bytes().get(cursor) {
        Some(b'Z') if cursor + 1 == value.len() => 0,
        Some(sign @ (b'+' | b'-')) if cursor + 6 == value.len() => {
            let oh = number(value, cursor + 1, cursor + 3)?;
            let om = number(value, cursor + 4, cursor + 6)?;
            if &value[cursor + 3..cursor + 4] != ":" || oh > 23 || om > 59 {
                return Err(Error::Index("invalid timestamp timezone".into()));
            }
            let seconds = (oh * 3600 + om * 60) as i64;
            if *sign == b'+' {
                seconds
            } else {
                -seconds
            }
        }
        _ => return Err(Error::Index("timestamp must include a timezone".into())),
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return Err(Error::Index("invalid timestamp value".into()));
    }
    let days = days_from_civil(year as i64, month, day);
    if days_from_civil_reverse(days) != (year as i64, month, day) {
        return Err(Error::Index("invalid calendar date".into()));
    }
    Ok(days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second.min(59) as i64 - offset)
}

fn number(value: &str, start: usize, end: usize) -> Result<u32> {
    value
        .get(start..end)
        .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| Error::Index("invalid timestamp number".into()))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - if month <= 2 { 1 } else { 0 };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = month as i64 + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_from_civil_reverse(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (mp + if mp < 10 { 3 } else { -9 }) as u32;
    year += if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

pub struct IndexLoader<'a> {
    pub client: &'a HttpClient,
    pub guard: &'a UrlGuard,
}

impl IndexLoader<'_> {
    pub fn load(&self, url: &str, bundled: &BundledIndex, keys: &[VerifyingKey]) -> SuiteIndex {
        let remote = (|| {
            let raw = self
                .client
                .get_bytes(url, self.guard, 16 * 1024 * 1024)
                .map_err(|e| format!("remote index could not be fetched: {e}"))?;
            let mut signature_url = url::Url::parse(url).map_err(|e| e.to_string())?;
            let path = format!("{}.sig", signature_url.path());
            signature_url.set_path(&path);
            let signature = self
                .client
                .get_bytes(signature_url.as_str(), self.guard, 4096)
                .map_err(|e| {
                    if e.to_string().contains("HTTP 404") {
                        "remote index signature is missing".into()
                    } else {
                        format!("remote index signature could not be fetched: {e}")
                    }
                })?;
            bundled.accept_remote(&raw, &signature, keys)
        })();
        match remote {
            Ok(index) => index,
            Err(reason) => bundled.fallback(reason),
        }
    }
}

#[derive(Clone, Debug)]
pub struct DescriptorCache {
    root: PathBuf,
}

impl DescriptorCache {
    pub fn new(paths: &SuitePaths) -> Self {
        Self {
            root: paths.descriptor_cache_dir(),
        }
    }
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self, entry: &IndexEntry) -> PathBuf {
        self.root.join(format!("{}.json", entry.sha256))
    }

    pub fn read(&self, entry: &IndexEntry) -> Result<Option<(Descriptor, Vec<u8>)>> {
        let path = self.path(entry);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(&path, e)),
        };
        match self.validate(entry, &bytes) {
            Ok(descriptor) => Ok(Some((descriptor, bytes))),
            Err(_) => Ok(None),
        }
    }

    pub fn put(&self, entry: &IndexEntry, bytes: &[u8]) -> Result<Descriptor> {
        let descriptor = self.validate(entry, bytes)?;
        atomic_write(&self.path(entry), bytes)?;
        Ok(descriptor)
    }

    pub fn fetch(
        &self,
        client: &HttpClient,
        guard: &UrlGuard,
        entry: &IndexEntry,
    ) -> Result<Descriptor> {
        if let Some((descriptor, _)) = self.read(entry)? {
            return Ok(descriptor);
        }
        let repo = entry.repo.strip_prefix("datasets/").unwrap_or(&entry.repo);
        let url = format!(
            "https://huggingface.co/{repo}/resolve/{}/{}.json",
            entry.revision, entry.id
        );
        let bytes = client.get_bytes(&url, guard, 16 * 1024 * 1024)?;
        self.put(entry, &bytes)
    }

    fn validate(&self, entry: &IndexEntry, bytes: &[u8]) -> Result<Descriptor> {
        if let Some(size) = entry.size {
            if bytes.len() as u64 != size {
                return Err(Error::SizeMismatch {
                    path: self.path(entry),
                    expected: size,
                    actual: bytes.len() as u64,
                });
            }
        }
        let actual = sha256_bytes(bytes);
        if actual != entry.sha256 {
            return Err(Error::HashMismatch {
                path: self.path(entry),
                expected: entry.sha256.clone(),
                actual,
            });
        }
        let descriptor = Descriptor::from_slice(bytes)?;
        if descriptor.id != entry.id {
            return Err(Error::Descriptor(format!(
                "descriptor id {} does not match index id {}",
                descriptor.id, entry.id
            )));
        }
        Ok(descriptor)
    }
}

pub fn descriptors_by_id(descriptors: Vec<Descriptor>) -> BTreeMap<String, Descriptor> {
    descriptors
        .into_iter()
        .map(|descriptor| (descriptor.id.clone(), descriptor))
        .collect()
}
