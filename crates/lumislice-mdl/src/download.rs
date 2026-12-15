use crate::store::{BlobStatus, Store, StoreFile};
use crate::util::{atomic_json, replace_file, sha256_file, temporary_path};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

const ALLOWED_SUFFIXES: &[&str] = &[
    "huggingface.co",
    "hf.co",
    "kaggle.com",
    "modelscope.cn",
    "drive.google.com",
    "docs.google.com",
    "googleusercontent.com",
    "github.com",
    "githubusercontent.com",
];

#[derive(Clone, Debug, Default)]
pub struct UrlGuard {
    allow_http: bool,
    allow_private: bool,
    extra_hosts: BTreeSet<String>,
}

impl UrlGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn loopback() -> Self {
        Self {
            allow_http: true,
            allow_private: true,
            extra_hosts: [
                "127.0.0.1".into(),
                "localhost".into(),
                "[::1]".into(),
                "::1".into(),
            ]
            .into(),
        }
    }

    pub fn with_extra_host(mut self, host: impl Into<String>) -> Self {
        self.extra_hosts.insert(host.into().to_ascii_lowercase());
        self
    }

    pub fn allow_http_for_testing(mut self, allow: bool) -> Self {
        self.allow_http = allow;
        self
    }

    pub fn check(&self, candidate: &str) -> Result<Url> {
        let url = Url::parse(candidate.trim()).map_err(|e| Error::UnsafeUrl(e.to_string()))?;
        let scheme = url.scheme();
        if scheme != "https" && !(self.allow_http && scheme == "http") {
            return Err(Error::UnsafeUrl("downloads must use HTTPS".into()));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(Error::UnsafeUrl("credentials in URLs are forbidden".into()));
        }
        let host = url
            .host_str()
            .ok_or_else(|| Error::UnsafeUrl("URL has no host".into()))?
            .trim_end_matches('.')
            .to_ascii_lowercase();
        let host_allowed = self.extra_hosts.contains(&host)
            || ALLOWED_SUFFIXES
                .iter()
                .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")));
        if !host_allowed {
            return Err(Error::UnsafeUrl(format!("host {host} is not allowlisted")));
        }
        if self.allow_private {
            return Ok(url);
        }
        let port = url
            .port_or_known_default()
            .ok_or_else(|| Error::UnsafeUrl("URL has no valid port".into()))?;
        let addresses = if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
            vec![ip]
        } else {
            (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|e| Error::UnsafeUrl(format!("could not resolve {host}: {e}")))?
                .map(|address| address.ip())
                .collect::<Vec<_>>()
        };
        if addresses.is_empty() {
            return Err(Error::UnsafeUrl(format!("could not resolve {host}")));
        }
        for address in addresses {
            if blocked_address(address) && !(scheme == "https" && fake_tunnel_address(address)) {
                return Err(Error::UnsafeUrl(format!(
                    "{host} resolves to a non-public address {address}"
                )));
            }
        }
        Ok(url)
    }
}

fn fake_tunnel_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let octets = ip.octets();
            octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)
        }
        IpAddr::V6(_) => false,
    }
}

fn blocked_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let o = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || (o[0] == 192 && o[1] == 0 && o[2] == 2)
                || (o[0] == 198 && o[1] == 51 && o[2] == 100)
                || (o[0] == 203 && o[1] == 0 && o[2] == 113)
                || o[0] >= 240
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        }
        IpAddr::V6(ip) => {
            let segments = ip.segments();
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || (segments[0] & 0xfe00) == 0xfc00
                || (segments[0] & 0xffc0) == 0xfe80
                || (segments[0] == 0x2001 && segments[1] == 0x0db8)
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|mapped| blocked_address(IpAddr::V4(mapped)))
        }
    }
}

#[derive(Clone, Debug)]
pub struct HttpClient {
    agent: ureq::Agent,
    timeout: Duration,
    max_redirects: usize,
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new(Duration::from_secs(30))
    }
}

impl HttpClient {
    pub fn new(timeout: Duration) -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(timeout)
                .build(),
            timeout,
            max_redirects: 5,
        }
    }

    pub fn get_bytes(&self, url: &str, guard: &UrlGuard, maximum: usize) -> Result<Vec<u8>> {
        let response = self.open(url, None, guard)?;
        if response.status != 200 {
            return Err(http_status(response.status));
        }
        if response
            .content_length()
            .is_some_and(|length| length > maximum as u64)
        {
            return Err(Error::Download(
                "response exceeds the metadata size limit".into(),
            ));
        }
        let mut bytes = Vec::new();
        response
            .response
            .into_reader()
            .take(maximum as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error::Download(format!("could not read response: {e}")))?;
        if bytes.len() > maximum {
            return Err(Error::Download(
                "response exceeds the metadata size limit".into(),
            ));
        }
        Ok(bytes)
    }

    fn open(
        &self,
        url: &str,
        range: Option<(u64, Option<u64>)>,
        guard: &UrlGuard,
    ) -> Result<HttpResponse> {
        let mut current = guard.check(url)?;
        for redirect in 0..=self.max_redirects {
            let mut request = self
                .agent
                .request("GET", current.as_str())
                .set("User-Agent", "lumislice-mdl/1")
                .timeout(self.timeout);
            if let Some((start, end)) = range {
                let value = match end {
                    Some(end) => format!("bytes={start}-{end}"),
                    None => format!("bytes={start}-"),
                };
                request = request.set("Range", &value);
            }
            let response = match request.call() {
                Ok(response) => response,
                Err(ureq::Error::Status(_, response)) => response,
                Err(ureq::Error::Transport(error)) => {
                    return Err(Error::Download(format!(
                        "transport error for {}: {error}",
                        current.host_str().unwrap_or("remote host")
                    )))
                }
            };
            let status = response.status();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if redirect == self.max_redirects {
                    return Err(Error::Download("too many HTTP redirects".into()));
                }
                let location = response
                    .header("Location")
                    .ok_or_else(|| Error::Download("redirect has no Location header".into()))?;
                let next = current
                    .join(location)
                    .map_err(|e| Error::UnsafeUrl(format!("invalid redirect: {e}")))?;
                current = guard.check(next.as_str())?;
                continue;
            }
            return Ok(HttpResponse {
                status,
                response,
                final_url: current,
            });
        }
        unreachable!()
    }
}

struct HttpResponse {
    status: u16,
    response: ureq::Response,
    #[allow(dead_code)]
    final_url: Url,
}

impl HttpResponse {
    fn content_length(&self) -> Option<u64> {
        self.response.header("Content-Length")?.parse().ok()
    }

    fn content_range(&self) -> Option<ContentRange> {
        ContentRange::parse(self.response.header("Content-Range")?)
    }
}

#[derive(Clone, Copy, Debug)]
struct ContentRange {
    start: u64,
    end: u64,
    total: Option<u64>,
}

impl ContentRange {
    fn parse(value: &str) -> Option<Self> {
        let value = value.strip_prefix("bytes ")?;
        let (span, total) = value.split_once('/')?;
        let (start, end) = span.split_once('-')?;
        let start = start.parse().ok()?;
        let end = end.parse().ok()?;
        if end < start {
            return None;
        }
        let total = if total == "*" {
            None
        } else {
            total.parse().ok()
        };
        Some(Self { start, end, total })
    }
}

fn http_status(status: u16) -> Error {
    Error::Download(format!("HTTP {status}"))
}

#[derive(Clone, Debug)]
pub struct DownloadOptions {
    pub retries_per_mirror: usize,
    pub segment_threshold: u64,
    pub segments: usize,
    pub chunk_size: usize,
    pub reserve_bytes: u64,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            retries_per_mirror: 2,
            segment_threshold: 256 * 1024 * 1024,
            segments: 4,
            chunk_size: 1024 * 1024,
            reserve_bytes: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DownloadProgress {
    pub received: u64,
    pub total: u64,
}

#[derive(Clone, Debug)]
pub struct Downloader {
    client: HttpClient,
    guard: UrlGuard,
    options: DownloadOptions,
}

impl Downloader {
    pub fn new(client: HttpClient, guard: UrlGuard, options: DownloadOptions) -> Self {
        Self {
            client,
            guard,
            options,
        }
    }

    pub fn download(&self, store: &Store, file: &StoreFile, urls: &[String]) -> Result<PathBuf> {
        self.download_with_progress(store, file, urls, |_| Ok(()))
    }

    pub fn download_with_progress(
        &self,
        store: &Store,
        file: &StoreFile,
        urls: &[String],
        mut progress: impl FnMut(DownloadProgress) -> Result<()>,
    ) -> Result<PathBuf> {
        if matches!(
            store.verify_or_reuse(file)?,
            BlobStatus::Ready | BlobStatus::Verified
        ) {
            return Ok(store.blob_path(&file.sha256));
        }
        if urls.is_empty() {
            return Err(Error::Download(format!("no mirrors for {}", file.path)));
        }
        let partial = store.partial_path(&file.sha256);
        let parts = parts_dir(&partial);
        self.preflight_space(store, file, &partial, &parts)?;
        let mut last_error = None;
        for url in urls {
            self.guard.check(url)?;
            for attempt in 0..self.options.retries_per_mirror.max(1) {
                match self.attempt_mirror(url, store, file, &partial, &parts, &mut progress) {
                    Ok(()) => {
                        store.publish_verified(file)?;
                        return Ok(store.blob_path(&file.sha256));
                    }
                    Err(error @ Error::HashMismatch { .. }) => {
                        remove_file_if_present(&partial)?;
                        remove_dir_if_present(&parts)?;
                        last_error = Some(error);
                        break;
                    }
                    Err(error @ Error::Io { .. }) => return Err(error),
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(error @ Error::UnsafeUrl(_)) => return Err(error),
                    Err(error) => {
                        last_error = Some(error);
                        if attempt + 1 < self.options.retries_per_mirror.max(1) {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
            }
        }
        Err(last_error
            .unwrap_or_else(|| Error::Download(format!("could not download {}", file.path))))
    }

    fn attempt_mirror(
        &self,
        url: &str,
        _store: &Store,
        file: &StoreFile,
        partial: &Path,
        parts: &Path,
        progress: &mut impl FnMut(DownloadProgress) -> Result<()>,
    ) -> Result<()> {
        self.check_partial(partial, file.size)?;
        if partial_size(partial)? == file.size {
            match verify_partial(partial, file) {
                Err(Error::HashMismatch { .. }) => remove_file_if_present(partial)?,
                result => return result,
            }
        }
        if parts.is_dir()
            || (file.size > self.options.segment_threshold && self.options.segments > 1)
        {
            match self.download_segments(url, file, partial, parts, progress) {
                Err(RangeFailure::Ignored) => {
                    remove_dir_if_present(parts)?;
                    truncate_partial(partial)?;
                    self.download_single(url, file, partial, progress)?;
                }
                Err(RangeFailure::Error(error)) => return Err(error),
                Ok(()) => {}
            }
        } else {
            self.download_single(url, file, partial, progress)?;
        }
        verify_partial(partial, file)
    }

    fn check_partial(&self, partial: &Path, expected: u64) -> Result<()> {
        let metadata = match fs::symlink_metadata(partial) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(Error::io(partial, e)),
        };
        if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
            return Err(Error::io(
                partial,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "partial download must be a regular non-symlink file",
                ),
            ));
        }
        if metadata.len() > expected {
            remove_file_if_present(partial)?;
        }
        Ok(())
    }

    fn download_single(
        &self,
        url: &str,
        file: &StoreFile,
        partial: &Path,
        progress: &mut impl FnMut(DownloadProgress) -> Result<()>,
    ) -> Result<()> {
        let existing = partial_size(partial)?;
        let range = (existing > 0).then_some((existing, None));
        let response = self.client.open(url, range, &self.guard)?;
        if response.status == 416 && existing == file.size {
            return Ok(());
        }
        let (append, start) = match response.status {
            200 => (false, 0),
            206 if existing > 0 => (true, existing),
            206 if existing == 0 => (true, 0),
            status => return Err(http_status(status)),
        };
        if response.status == 206 {
            let content = response
                .content_range()
                .ok_or_else(|| Error::Download("206 response has no valid Content-Range".into()))?;
            if content.start != start
                || content.end.checked_add(1) != Some(file.size)
                || content.total.is_some_and(|total| total != file.size)
            {
                return Err(Error::Download(
                    "206 Content-Range does not match the requested resume offset".into(),
                ));
            }
        }
        if !append && existing > 0 {
            truncate_partial(partial)?;
        }
        if let Some(length) = response.content_length() {
            if start.saturating_add(length) > file.size {
                return Err(Error::Download(
                    "response would exceed the expected file size".into(),
                ));
            }
        }
        let parent = partial.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        let mut output = OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(partial)
            .map_err(|e| Error::io(partial, e))?;
        let remaining = file.size.saturating_sub(start);
        let written = copy_response(
            response.response,
            &mut output,
            remaining,
            self.options.chunk_size,
            |received| {
                progress(DownloadProgress {
                    received: start + received,
                    total: file.size,
                })
            },
        )?;
        output.sync_all().map_err(|e| Error::io(partial, e))?;
        if written != remaining {
            return Err(Error::Download(format!(
                "connection ended after {} of {remaining} remaining bytes",
                written
            )));
        }
        Ok(())
    }

    fn download_segments(
        &self,
        url: &str,
        file: &StoreFile,
        partial: &Path,
        parts: &Path,
        progress: &mut impl FnMut(DownloadProgress) -> Result<()>,
    ) -> std::result::Result<(), RangeFailure> {
        let prefix = partial_size(partial).map_err(RangeFailure::Error)?;
        if prefix >= file.size {
            return Ok(());
        }
        fs::create_dir_all(parts).map_err(|e| RangeFailure::Error(Error::io(parts, e)))?;
        if fs::symlink_metadata(parts)
            .map_err(|e| RangeFailure::Error(Error::io(parts, e)))?
            .file_type()
            .is_symlink()
        {
            return Err(RangeFailure::Error(Error::io(
                parts,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "parts directory must not be a symlink",
                ),
            )));
        }
        let count = resume_segment_count(parts, self.options.segments.max(2))
            .map_err(RangeFailure::Error)?;
        atomic_json(&parts.join("layout"), &SegmentLayout { segments: count })
            .map_err(RangeFailure::Error)?;
        let ranges = segment_ranges(prefix, file.size, count);
        for (index, (start, end)) in ranges.iter().copied().enumerate() {
            let path = parts.join(format!("{index:04}"));
            self.download_part(url, file.size, (start, end), &path, prefix, progress)
                .map_err(|error| match error {
                    PartError::RangeIgnored => RangeFailure::Ignored,
                    PartError::Other(error) => RangeFailure::Error(error),
                })?;
        }
        self.assemble_parts(partial, parts, &ranges)
            .map_err(RangeFailure::Error)?;
        remove_dir_if_present(parts).map_err(RangeFailure::Error)?;
        progress(DownloadProgress {
            received: file.size,
            total: file.size,
        })
        .map_err(RangeFailure::Error)
    }

    fn download_part(
        &self,
        url: &str,
        total_size: u64,
        range: (u64, u64),
        path: &Path,
        prefix: u64,
        progress: &mut impl FnMut(DownloadProgress) -> Result<()>,
    ) -> std::result::Result<(), PartError> {
        let (start, end) = range;
        let expected = end - start + 1;
        let existing = match fs::symlink_metadata(path) {
            Ok(metadata)
                if metadata.file_type().is_file() && !metadata.file_type().is_symlink() =>
            {
                metadata.len()
            }
            Ok(_) => {
                return Err(PartError::Other(Error::io(
                    path,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "part must be a regular non-symlink file",
                    ),
                )))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(PartError::Other(Error::io(path, e))),
        };
        if existing > expected {
            File::create(path).map_err(|e| PartError::Other(Error::io(path, e)))?;
        }
        let existing = existing.min(expected);
        if existing == expected {
            return Ok(());
        }
        let range_start = start + existing;
        let response = self
            .client
            .open(url, Some((range_start, Some(end))), &self.guard)
            .map_err(PartError::Other)?;
        if response.status == 200 {
            return Err(PartError::RangeIgnored);
        }
        if response.status != 206 {
            return Err(PartError::Other(http_status(response.status)));
        }
        let range = response.content_range().ok_or_else(|| {
            PartError::Other(Error::Download(
                "segment response has no Content-Range".into(),
            ))
        })?;
        if range.start != range_start
            || range.end > end
            || range.total.is_some_and(|total| total != total_size)
        {
            return Err(PartError::Other(Error::Download(
                "segment Content-Range does not match request".into(),
            )));
        }
        let remaining = expected - existing;
        if response
            .content_length()
            .is_some_and(|length| length > remaining)
        {
            return Err(PartError::Other(Error::Download(
                "segment exceeds its expected length".into(),
            )));
        }
        let mut output = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| PartError::Other(Error::io(path, e)))?;
        let written = copy_response(
            response.response,
            &mut output,
            remaining,
            self.options.chunk_size,
            |received| {
                progress(DownloadProgress {
                    received: prefix + start - prefix + existing + received,
                    total: total_size,
                })
            },
        )
        .map_err(PartError::Other)?;
        output
            .sync_all()
            .map_err(|e| PartError::Other(Error::io(path, e)))?;
        if written != remaining {
            return Err(PartError::Other(Error::Download(
                "segment connection ended early".into(),
            )));
        }
        Ok(())
    }

    fn assemble_parts(&self, partial: &Path, parts: &Path, ranges: &[(u64, u64)]) -> Result<()> {
        let temporary = temporary_path(partial, "assembling");
        let result = (|| {
            let mut output = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)
                .map_err(|e| Error::io(&temporary, e))?;
            if partial.is_file() {
                let mut input = File::open(partial).map_err(|e| Error::io(partial, e))?;
                std::io::copy(&mut input, &mut output).map_err(|e| Error::io(&temporary, e))?;
            }
            for index in 0..ranges.len() {
                let path = parts.join(format!("{index:04}"));
                let mut input = File::open(&path).map_err(|e| Error::io(&path, e))?;
                std::io::copy(&mut input, &mut output).map_err(|e| Error::io(&temporary, e))?;
            }
            output.sync_all().map_err(|e| Error::io(&temporary, e))?;
            drop(output);
            replace_file(&temporary, partial)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    fn preflight_space(
        &self,
        store: &Store,
        file: &StoreFile,
        partial: &Path,
        parts: &Path,
    ) -> Result<()> {
        let parent = store.blobs_dir();
        fs::create_dir_all(&parent).map_err(|e| Error::io(&parent, e))?;
        let mut have = partial_size(partial)?;
        if parts.is_dir() {
            for entry in fs::read_dir(parts).map_err(|e| Error::io(parts, e))? {
                let entry = entry.map_err(|e| Error::io(parts, e))?;
                if entry.file_name() != "layout"
                    && entry.file_type().is_ok_and(|kind| kind.is_file())
                {
                    have = have.saturating_add(
                        entry
                            .metadata()
                            .map_err(|e| Error::io(entry.path(), e))?
                            .len(),
                    );
                }
            }
        }
        let needed = file
            .size
            .saturating_sub(have.min(file.size))
            .saturating_add(self.options.reserve_bytes);
        let available = available_space(&parent)?;
        if available < needed {
            return Err(Error::InsufficientSpace { needed, available });
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SegmentLayout {
    segments: usize,
}

enum RangeFailure {
    Ignored,
    Error(Error),
}
enum PartError {
    RangeIgnored,
    Other(Error),
}

impl From<Error> for PartError {
    fn from(value: Error) -> Self {
        Self::Other(value)
    }
}

fn copy_response(
    response: ureq::Response,
    output: &mut File,
    maximum: u64,
    chunk_size: usize,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<u64> {
    let mut reader = response.into_reader();
    let mut buffer = vec![0_u8; chunk_size.max(4096)];
    let mut written = 0_u64;
    loop {
        let wanted = buffer
            .len()
            .min((maximum + 1).saturating_sub(written) as usize);
        if wanted == 0 {
            break;
        }
        let read = reader
            .read(&mut buffer[..wanted])
            .map_err(|e| Error::Download(format!("response read failed: {e}")))?;
        if read == 0 {
            break;
        }
        if written + read as u64 > maximum {
            return Err(Error::Download(
                "response exceeds the expected byte count".into(),
            ));
        }
        output
            .write_all(&buffer[..read])
            .map_err(|e| Error::io(output_path_placeholder(), e))?;
        written += read as u64;
        progress(written)?;
    }
    Ok(written)
}

fn output_path_placeholder() -> PathBuf {
    PathBuf::from("<download>")
}

fn verify_partial(partial: &Path, file: &StoreFile) -> Result<()> {
    let size = partial_size(partial)?;
    if size != file.size {
        return Err(Error::SizeMismatch {
            path: partial.into(),
            expected: file.size,
            actual: size,
        });
    }
    let actual = sha256_file(partial)?;
    if actual != file.sha256 {
        return Err(Error::HashMismatch {
            path: partial.into(),
            expected: file.sha256.clone(),
            actual,
        });
    }
    Ok(())
}

fn partial_size(partial: &Path) -> Result<u64> {
    match fs::symlink_metadata(partial) {
        Ok(metadata) if metadata.file_type().is_file() && !metadata.file_type().is_symlink() => {
            Ok(metadata.len())
        }
        Ok(_) => Err(Error::io(
            partial,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "partial is not a regular file",
            ),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(Error::io(partial, e)),
    }
}

fn truncate_partial(partial: &Path) -> Result<()> {
    if partial.exists() {
        File::create(partial)
            .map_err(|e| Error::io(partial, e))?
            .sync_all()
            .map_err(|e| Error::io(partial, e))?;
    }
    Ok(())
}

fn parts_dir(partial: &Path) -> PathBuf {
    partial.with_file_name(format!(
        "{}.parts",
        partial.file_name().unwrap_or_default().to_string_lossy()
    ))
}

fn resume_segment_count(parts: &Path, planned: usize) -> Result<usize> {
    let layout = parts.join("layout");
    if layout.is_file() {
        if let Ok(layout) = crate::util::read_json::<SegmentLayout>(&layout) {
            if layout.segments >= 2 {
                return Ok(layout.segments);
            }
        }
    }
    let mut highest = None;
    for entry in fs::read_dir(parts).map_err(|e| Error::io(parts, e))? {
        let entry = entry.map_err(|e| Error::io(parts, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.len() == 4
            && name.bytes().all(|b| b.is_ascii_digit())
            && entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            let index = name.parse::<usize>().unwrap_or(0);
            highest = Some(highest.map_or(index, |old: usize| old.max(index)));
        }
    }
    Ok(highest.map_or(planned, |index| (index + 1).max(2)))
}

fn segment_ranges(start: u64, size: u64, segments: usize) -> Vec<(u64, u64)> {
    let span = size - start;
    let count = segments.min(span as usize).max(1) as u64;
    (0..count)
        .map(|index| {
            let begin = start + span * index / count;
            let end = start + span * (index + 1) / count - 1;
            (begin, end)
        })
        .collect()
}

fn remove_file_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}

fn remove_dir_if_present(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::io(
            path,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing to remove symlinked parts directory",
            ),
        )),
        Ok(metadata) if metadata.file_type().is_dir() => {
            fs::remove_dir_all(path).map_err(|e| Error::io(path, e))
        }
        Ok(_) => remove_file_if_present(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(path, e)),
    }
}

#[cfg(unix)]
fn available_space(path: &Path) -> Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let mut path_bytes = path.as_os_str().as_bytes().to_vec();
    path_bytes.push(0);
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: path is NUL terminated and stat points to writable storage.
    let result = unsafe { libc::statvfs(path_bytes.as_ptr().cast(), stat.as_mut_ptr()) };
    if result != 0 {
        return Err(Error::io(path, std::io::Error::last_os_error()));
    }
    // SAFETY: statvfs returned success and initialized the structure.
    let stat = unsafe { stat.assume_init() };
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

#[cfg(windows)]
fn available_space(path: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0_u64;
    // SAFETY: path is NUL terminated and free points to writable storage.
    let result = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        Err(Error::io(path, std::io::Error::last_os_error()))
    } else {
        Ok(free)
    }
}
