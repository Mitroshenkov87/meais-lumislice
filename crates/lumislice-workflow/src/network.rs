use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::str::FromStr;
use std::time::{Duration, Instant};

const DISCOVERY_REQUEST: &str = "LUMISLICE_DISCOVER_V1";
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_STATUS_BYTES: usize = 1024 * 1024;
const MAX_DISCOVERY_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkProtocol {
    HttpJsonV1,
}

impl FromStr for NetworkProtocol {
    type Err = NetworkError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "http-json-v1" => Ok(Self::HttpJsonV1),
            _ => Err(NetworkError::UnsupportedProtocol(value.to_owned())),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NetworkPrinterDescriptor {
    pub id: String,
    pub name: String,
    pub protocol: NetworkProtocol,
}

impl NetworkPrinterDescriptor {
    pub fn http_json_v1(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            protocol: NetworkProtocol::HttpJsonV1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredPrinter {
    pub descriptor: NetworkPrinterDescriptor,
    pub address: String,
    pub port: u16,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrinterStatus {
    pub state: String,
    pub job: Option<String>,
    pub progress_percent: Option<f32>,
    pub current_layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UploadReceipt {
    pub id: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("printer is not supported by a declared network interface: {0}")]
    UnsupportedPrinter(String),
    #[error("unsupported printer network protocol: {0}")]
    UnsupportedProtocol(String),
    #[error("invalid printer network response: {0}")]
    InvalidResponse(String),
    #[error("printer network I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("printer returned HTTP {status} for {method} {path}: {message}")]
    HttpStatus {
        method: String,
        path: String,
        status: u16,
        message: String,
    },
    #[error("invalid printer network JSON: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, NetworkError>;

pub trait SupportedPrinterInterface {
    fn descriptor(&self) -> &NetworkPrinterDescriptor;
    fn upload(&self, file_name: &str, bytes: &[u8]) -> Result<UploadReceipt>;
    fn status(&self) -> Result<PrinterStatus>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetworkOptions {
    pub timeout: Duration,
    pub max_retries: u32,
    pub retry_delay: Duration,
}

impl Default for NetworkOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(5),
            max_retries: 2,
            retry_delay: Duration::from_millis(50),
        }
    }
}

pub fn connect(
    descriptor: NetworkPrinterDescriptor,
    address: impl Into<String>,
    port: u16,
) -> Result<Box<dyn SupportedPrinterInterface + Send>> {
    connect_with_options(descriptor, address, port, NetworkOptions::default())
}

pub fn connect_with_options(
    descriptor: NetworkPrinterDescriptor,
    address: impl Into<String>,
    port: u16,
    options: NetworkOptions,
) -> Result<Box<dyn SupportedPrinterInterface + Send>> {
    if options.timeout.is_zero() {
        return Err(NetworkError::UnsupportedPrinter(
            "network timeout must be greater than zero".into(),
        ));
    }
    if descriptor.id.trim().is_empty() || descriptor.name.trim().is_empty() {
        return Err(NetworkError::UnsupportedPrinter(
            "a supported printer id and name are required".into(),
        ));
    }
    let address = address.into();
    validate_host(&address)?;
    match descriptor.protocol {
        NetworkProtocol::HttpJsonV1 => Ok(Box::new(HttpJsonV1Printer {
            descriptor,
            address,
            port,
            options,
        })),
    }
}

pub fn upload_file(printer: &dyn SupportedPrinterInterface, path: &Path) -> Result<UploadReceipt> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            NetworkError::UnsupportedPrinter("upload path needs a UTF-8 file name".into())
        })?;
    let bytes = std::fs::read(path)?;
    printer.upload(file_name, &bytes)
}

pub fn discover(address: &str, port: u16, timeout: Duration) -> Result<Vec<DiscoveredPrinter>> {
    validate_host(address)?;
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(50)))?;
    socket.send_to(DISCOVERY_REQUEST.as_bytes(), (address, port))?;
    let deadline = Instant::now() + timeout;
    let mut printers = Vec::new();
    while Instant::now() < deadline && printers.len() < 64 {
        let mut bytes = [0_u8; MAX_DISCOVERY_BYTES];
        let (size, peer) = match socket.recv_from(&mut bytes) {
            Ok(received) => received,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let response: DiscoveryResponse = match serde_json::from_slice(&bytes[..size]) {
            Ok(response) => response,
            Err(_) => continue,
        };
        if validate_descriptor(&response.printer).is_err() || response.port == 0 {
            continue;
        }
        let address = response
            .address
            .filter(|address| validate_host(address).is_ok())
            .unwrap_or_else(|| peer.ip().to_string());
        let discovered = DiscoveredPrinter {
            descriptor: response.printer,
            address,
            port: response.port,
        };
        if !printers.iter().any(|existing: &DiscoveredPrinter| {
            existing.descriptor.id == discovered.descriptor.id
                && existing.address == discovered.address
                && existing.port == discovered.port
        }) {
            printers.push(discovered);
        }
    }
    Ok(printers)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoveryResponse {
    printer: NetworkPrinterDescriptor,
    address: Option<String>,
    port: u16,
}

struct HttpJsonV1Printer {
    descriptor: NetworkPrinterDescriptor,
    address: String,
    port: u16,
    options: NetworkOptions,
}

impl SupportedPrinterInterface for HttpJsonV1Printer {
    fn descriptor(&self) -> &NetworkPrinterDescriptor {
        &self.descriptor
    }

    fn upload(&self, file_name: &str, bytes: &[u8]) -> Result<UploadReceipt> {
        if file_name.is_empty() || file_name.len() > 255 || file_name.contains(['/', '\\']) {
            return Err(NetworkError::UnsupportedPrinter(
                "upload requires a plain file name".into(),
            ));
        }
        let path = format!("/api/v1/files/{}", percent_encode(file_name));
        let mut attempt = 0;
        loop {
            match self.upload_attempt(&path, bytes, true) {
                Ok(receipt) => return Ok(receipt),
                Err(error) if is_retryable(&error) && attempt < self.options.max_retries => {
                    attempt += 1;
                    std::thread::sleep(retry_delay(self.options, attempt));
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn status(&self) -> Result<PrinterStatus> {
        let response =
            self.request_with_retries("GET", "/api/v1/status", &[], "application/json")?;
        let status: PrinterStatus = serde_json::from_slice(&response.body)?;
        if status.state.trim().is_empty()
            || status
                .progress_percent
                .is_some_and(|value| !value.is_finite() || !(0.0..=100.0).contains(&value))
            || matches!((status.current_layer, status.total_layers), (Some(current), Some(total)) if current > total)
        {
            return Err(NetworkError::InvalidResponse(
                "status contains an empty state or invalid progress".into(),
            ));
        }
        Ok(status)
    }
}

impl HttpJsonV1Printer {
    fn upload_attempt(&self, path: &str, bytes: &[u8], resume: bool) -> Result<UploadReceipt> {
        let mut offset = 0;
        if resume {
            let response = self.request("HEAD", path, &[], "application/octet-stream");
            match response {
                Ok(response) => {
                    offset = response
                        .headers
                        .get("upload-offset")
                        .ok_or_else(|| {
                            NetworkError::InvalidResponse(
                                "resumable upload response has no Upload-Offset".into(),
                            )
                        })?
                        .parse::<usize>()
                        .map_err(|_| {
                            NetworkError::InvalidResponse(
                                "resumable Upload-Offset is not an integer".into(),
                            )
                        })?;
                    if offset > bytes.len() {
                        return Err(NetworkError::InvalidResponse(format!(
                            "resumable Upload-Offset {offset} exceeds the file size {}",
                            bytes.len()
                        )));
                    }
                }
                Err(NetworkError::HttpStatus {
                    status: 404 | 405, ..
                }) => {}
                Err(error) => return Err(error),
            }
        }
        if offset == bytes.len() && resume {
            return Ok(UploadReceipt {
                id: None,
                state: Some("accepted".into()),
            });
        }
        let (method, content_type) = if offset == 0 {
            ("POST", "application/octet-stream")
        } else {
            ("PATCH", "application/offset+octet-stream")
        };
        let response = self.request_with_headers(
            method,
            path,
            &bytes[offset..],
            content_type,
            &[
                ("Upload-Offset", offset.to_string()),
                (
                    "Content-Range",
                    if bytes.is_empty() {
                        "bytes */0".into()
                    } else {
                        format!("bytes {offset}-{}/{}", bytes.len() - 1, bytes.len())
                    },
                ),
            ],
        )?;
        if response.body.is_empty() {
            return Ok(UploadReceipt {
                id: None,
                state: Some("accepted".into()),
            });
        }
        Ok(serde_json::from_slice(&response.body)?)
    }

    fn request_with_retries(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: &str,
    ) -> Result<HttpResponse> {
        let mut attempt = 0;
        loop {
            match self.request(method, path, body, content_type) {
                Ok(response) => return Ok(response),
                Err(error) if is_retryable(&error) && attempt < self.options.max_retries => {
                    attempt += 1;
                    std::thread::sleep(retry_delay(self.options, attempt));
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: &str,
    ) -> Result<HttpResponse> {
        self.request_with_headers(method, path, body, content_type, &[])
    }

    fn request_with_headers(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: &str,
        extra_headers: &[(&str, String)],
    ) -> Result<HttpResponse> {
        let addresses: Vec<SocketAddr> = (self.address.as_str(), self.port)
            .to_socket_addrs()?
            .collect();
        if addresses.is_empty() {
            return Err(NetworkError::InvalidResponse(
                "printer address did not resolve".into(),
            ));
        }
        let mut last_error = None;
        for address in addresses {
            match TcpStream::connect_timeout(&address, self.options.timeout) {
                Ok(stream) => {
                    return self.request_over(
                        stream,
                        method,
                        path,
                        body,
                        content_type,
                        extra_headers,
                    );
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error
            .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no address"))
            .into())
    }

    fn request_over(
        &self,
        mut stream: TcpStream,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: &str,
        extra_headers: &[(&str, String)],
    ) -> Result<HttpResponse> {
        stream.set_read_timeout(Some(self.options.timeout))?;
        stream.set_write_timeout(Some(self.options.timeout))?;
        let extra = extra_headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}\r\n"))
            .collect::<String>();
        let header = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
            self.address,
            body.len()
        );
        stream.write_all(header.as_bytes())?;
        stream.write_all(body)?;
        stream.flush()?;
        let response = read_http_response(&mut stream)?;
        if !(200..300).contains(&response.status) {
            let message = String::from_utf8_lossy(&response.body)
                .trim()
                .chars()
                .take(512)
                .collect::<String>();
            return Err(NetworkError::HttpStatus {
                method: method.into(),
                path: path.into(),
                status: response.status,
                message: if message.is_empty() {
                    "no response detail".into()
                } else {
                    message
                },
            });
        }
        Ok(response)
    }
}

struct HttpResponse {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_http_response(stream: &mut TcpStream) -> Result<HttpResponse> {
    let mut bytes = Vec::new();
    let header_end = loop {
        if let Some(position) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        if bytes.len() >= MAX_HEADER_BYTES {
            return Err(NetworkError::InvalidResponse(
                "HTTP headers exceed 64 KiB".into(),
            ));
        }
        let mut chunk = [0_u8; 4096];
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return Err(NetworkError::InvalidResponse(
                "connection ended before HTTP headers".into(),
            ));
        }
        bytes.extend_from_slice(&chunk[..count]);
    };
    let header = std::str::from_utf8(&bytes[..header_end])
        .map_err(|_| NetworkError::InvalidResponse("HTTP headers are not UTF-8".into()))?;
    let mut lines = header.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| NetworkError::InvalidResponse("HTTP status line is malformed".into()))?;
    let mut content_length = None;
    let mut headers = BTreeMap::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.to_ascii_lowercase();
        let value = value.trim();
        if headers.insert(name.clone(), value.to_owned()).is_some() {
            return Err(NetworkError::InvalidResponse(format!(
                "HTTP response repeats the {name} header"
            )));
        }
        if name == "content-length" {
            content_length = Some(value.parse::<usize>().map_err(|_| {
                NetworkError::InvalidResponse("HTTP Content-Length is malformed".into())
            })?);
        }
        if name.eq_ignore_ascii_case("transfer-encoding")
            && !value.trim().eq_ignore_ascii_case("identity")
        {
            return Err(NetworkError::InvalidResponse(
                "chunked HTTP responses are not supported by HTTP JSON v1".into(),
            ));
        }
    }
    let content_length = content_length.ok_or_else(|| {
        NetworkError::InvalidResponse("HTTP response has no Content-Length".into())
    })?;
    if content_length > MAX_STATUS_BYTES {
        return Err(NetworkError::InvalidResponse(
            "HTTP response body exceeds 1 MiB".into(),
        ));
    }
    let mut body = bytes[header_end..].to_vec();
    if body.len() > content_length {
        body.truncate(content_length);
    }
    while body.len() < content_length {
        let mut chunk = [0_u8; 8192];
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return Err(NetworkError::InvalidResponse(
                "connection ended before the HTTP body".into(),
            ));
        }
        body.extend_from_slice(&chunk[..count]);
    }
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

fn is_retryable(error: &NetworkError) -> bool {
    matches!(error, NetworkError::Io(_))
        || matches!(
            error,
            NetworkError::HttpStatus {
                status: 408 | 429 | 500..=599,
                ..
            }
        )
}

fn retry_delay(options: NetworkOptions, attempt: u32) -> Duration {
    options
        .retry_delay
        .checked_mul(1_u32 << attempt.saturating_sub(1).min(10))
        .unwrap_or(Duration::from_secs(1))
}

fn validate_descriptor(descriptor: &NetworkPrinterDescriptor) -> Result<()> {
    if descriptor.id.trim().is_empty() || descriptor.name.trim().is_empty() {
        return Err(NetworkError::UnsupportedPrinter(
            "discovered printer has no id or name".into(),
        ));
    }
    Ok(())
}

fn validate_host(address: &str) -> Result<()> {
    if address.trim().is_empty()
        || address.len() > 253
        || address.contains(['/', '\r', '\n', '\0', ' '])
    {
        return Err(NetworkError::UnsupportedPrinter(
            "printer host must be a plain host name or IP address".into(),
        ));
    }
    Ok(())
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn descriptor() -> NetworkPrinterDescriptor {
        NetworkPrinterDescriptor::http_json_v1("local-test", "Local test printer")
    }

    #[test]
    fn upload_and_monitor_use_the_declared_http_json_interface() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (path_sender, path_receiver) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut probe, _) = listener.accept().unwrap();
            assert!(read_request(&mut probe).starts_with(b"HEAD /api/v1/files/"));
            respond(&mut probe, "404 Not Found", b"");
            let (mut upload, _) = listener.accept().unwrap();
            let request = read_request(&mut upload);
            let split = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .unwrap()
                + 4;
            path_sender
                .send(String::from_utf8(request[..split].to_vec()).unwrap())
                .unwrap();
            assert_eq!(&request[split..], b"print bytes");
            respond(
                &mut upload,
                "202 Accepted",
                br#"{"id":"job-7","state":"queued"}"#,
            );
            let (mut status, _) = listener.accept().unwrap();
            read_request(&mut status);
            respond(&mut status, "200 OK", br#"{"state":"printing","job":"job-7","progress_percent":42.5,"current_layer":17,"total_layers":40,"message":null}"#);
        });
        let printer = connect(descriptor(), "127.0.0.1", port).unwrap();
        let receipt = printer.upload("test job.ctb", b"print bytes").unwrap();
        assert_eq!(receipt.id.as_deref(), Some("job-7"));
        assert!(path_receiver
            .recv()
            .unwrap()
            .starts_with("POST /api/v1/files/test%20job.ctb "));
        let status = printer.status().unwrap();
        assert_eq!(status.state, "printing");
        assert_eq!(status.current_layer, Some(17));
        server.join().unwrap();
    }

    #[test]
    fn upload_resumes_from_the_server_offset_with_a_ranged_patch() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut probe, _) = listener.accept().unwrap();
            assert!(read_request(&mut probe).starts_with(b"HEAD /api/v1/files/job.ctb "));
            write!(
                probe,
                "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nUpload-Offset: 5\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let (mut upload, _) = listener.accept().unwrap();
            let request = read_request(&mut upload);
            let split = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .unwrap()
                + 4;
            let headers = String::from_utf8(request[..split].to_vec()).unwrap();
            assert!(headers.starts_with("PATCH /api/v1/files/job.ctb "));
            assert!(headers.contains("Upload-Offset: 5\r\n"));
            assert!(headers.contains("Content-Range: bytes 5-10/11\r\n"));
            assert_eq!(&request[split..], b" bytes");
            respond(
                &mut upload,
                "200 OK",
                br#"{"id":"resumed","state":"queued"}"#,
            );
        });
        let printer = connect(descriptor(), "127.0.0.1", port).unwrap();
        let receipt = printer.upload("job.ctb", b"print bytes").unwrap();
        assert_eq!(receipt.id.as_deref(), Some("resumed"));
        server.join().unwrap();
    }

    #[test]
    fn transient_status_failures_are_retried_and_http_errors_include_details() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            read_request(&mut first);
            respond(&mut first, "503 Service Unavailable", b"busy");
            let (mut second, _) = listener.accept().unwrap();
            read_request(&mut second);
            respond(&mut second, "200 OK", br#"{"state":"idle","job":null,"progress_percent":null,"current_layer":null,"total_layers":null,"message":null}"#);
        });
        let options = NetworkOptions {
            retry_delay: Duration::ZERO,
            ..NetworkOptions::default()
        };
        let printer = connect_with_options(descriptor(), "127.0.0.1", port, options).unwrap();
        assert_eq!(printer.status().unwrap().state, "idle");
        server.join().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            respond(
                &mut stream,
                "422 Unprocessable Entity",
                b"invalid layer data",
            );
        });
        let printer = connect_with_options(descriptor(), "127.0.0.1", port, options).unwrap();
        let error = printer.status().unwrap_err().to_string();
        assert!(error.contains("HTTP 422 for GET /api/v1/status"));
        assert!(error.contains("invalid layer data"));
        server.join().unwrap();
    }

    #[test]
    fn discovery_accepts_only_valid_supported_descriptors() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut request = [0_u8; 128];
            let (_, peer) = socket.recv_from(&mut request).unwrap();
            let response = br#"{"printer":{"id":"mock-1","name":"Mock printer","protocol":"http-json-v1"},"address":"127.0.0.1","port":8080}"#;
            socket.send_to(response, peer).unwrap();
        });
        let found = discover("127.0.0.1", port, Duration::from_millis(150)).unwrap();
        server.join().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].descriptor.id, "mock-1");
        assert_eq!(found[0].port, 8080);
    }

    #[test]
    fn read_timeout_is_bounded_and_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            std::thread::sleep(Duration::from_millis(60));
            drop(stream);
        });
        let printer = connect_with_options(
            descriptor(),
            "127.0.0.1",
            port,
            NetworkOptions {
                timeout: Duration::from_millis(10),
                max_retries: 0,
                retry_delay: Duration::ZERO,
            },
        )
        .unwrap();
        assert!(matches!(printer.status(), Err(NetworkError::Io(_))));
        server.join().unwrap();
    }

    #[test]
    fn unsupported_interfaces_fail_before_network_activity() {
        assert!(matches!(
            "vendor-secret-protocol".parse::<NetworkProtocol>(),
            Err(NetworkError::UnsupportedProtocol(_))
        ));
        let invalid = NetworkPrinterDescriptor::http_json_v1("", "Missing id");
        assert!(matches!(
            connect(invalid, "127.0.0.1", 80),
            Err(NetworkError::UnsupportedPrinter(_))
        ));
        assert!(matches!(
            connect(descriptor(), "http://127.0.0.1", 80),
            Err(NetworkError::UnsupportedPrinter(_))
        ));
    }

    fn respond(stream: &mut TcpStream, status: &str, body: &[u8]) {
        write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(body).unwrap();
    }

    fn read_request(stream: &mut TcpStream) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 1024];
        loop {
            let count = stream.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length = headers
                    .split("\r\n")
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    break;
                }
            }
        }
        bytes
    }
}
