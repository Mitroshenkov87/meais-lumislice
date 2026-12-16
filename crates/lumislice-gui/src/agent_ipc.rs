use eframe::egui;
use lumislice_control::{
    read_frame, write_frame, CommandEnvelope, ControlError, IpcClientHello, IpcResponse,
    IpcServerHello, IPC_PROTOCOL_VERSION, MAX_IPC_REQUEST_BYTES, MAX_IPC_RESPONSE_BYTES,
};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct AgentRequest {
    pub envelope: CommandEnvelope,
    pub read_only: bool,
    pub response: Sender<IpcResponse>,
}

pub struct AgentIpc {
    receiver: Receiver<AgentRequest>,
    active: Arc<AtomicBool>,
    endpoint: PathBuf,
    session_id: String,
    read_only: bool,
}

impl AgentIpc {
    #[cfg(unix)]
    pub fn spawn(
        endpoint: Option<PathBuf>,
        read_only: bool,
        ctx: &egui::Context,
    ) -> Result<Self, String> {
        let endpoint = endpoint.unwrap_or_else(lumislice_control::default_gui_endpoint);
        prepare_endpoint(&endpoint)?;
        let listener = std::os::unix::net::UnixListener::bind(&endpoint)
            .map_err(|error| format!("Cannot bind agent IPC socket: {error}"))?;
        std::fs::set_permissions(&endpoint, std::fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let session_id = format!("gui-{}-{unique}", std::process::id());
        let active = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = mpsc::channel::<AgentRequest>();
        let thread_active = Arc::clone(&active);
        let thread_session_id = session_id.clone();
        let repaint = ctx.clone();
        std::thread::Builder::new()
            .name("lumislice-agent-ipc".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    match stream {
                        Ok(stream) => {
                            thread_active.store(true, Ordering::Release);
                            handle_client(
                                stream,
                                read_only,
                                &thread_session_id,
                                &sender,
                                &thread_active,
                                &repaint,
                            );
                            thread_active.store(false, Ordering::Release);
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            receiver,
            active,
            endpoint,
            session_id,
            read_only,
        })
    }

    #[cfg(not(unix))]
    pub fn spawn(
        _endpoint: Option<PathBuf>,
        _read_only: bool,
        _ctx: &egui::Context,
    ) -> Result<Self, String> {
        Err("GUI agent IPC currently requires a Unix domain socket".into())
    }

    pub fn try_recv(&self) -> Option<AgentRequest> {
        self.receiver.try_recv().ok()
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }

    pub fn disconnect(&self) {
        self.active.store(false, Ordering::Release);
    }
}

impl Drop for AgentIpc {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

#[cfg(unix)]
fn prepare_endpoint(endpoint: &Path) -> Result<(), String> {
    let parent = endpoint
        .parent()
        .ok_or("Agent IPC endpoint needs a parent directory")?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| error.to_string())?;
    match std::fs::symlink_metadata(endpoint) {
        Ok(metadata) => {
            if !metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() } {
                return Err(
                    "Refusing to replace an endpoint that is not a same-user socket".into(),
                );
            }
            if std::os::unix::net::UnixStream::connect(endpoint).is_ok() {
                return Err("Another GUI instance already accepts agent control here".into());
            }
            std::fs::remove_file(endpoint).map_err(|error| error.to_string())?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    if endpoint.as_os_str().len() > 100 {
        return Err("Agent IPC socket path is too long".into());
    }
    Ok(())
}

#[cfg(unix)]
fn handle_client(
    mut stream: std::os::unix::net::UnixStream,
    server_read_only: bool,
    session_id: &str,
    sender: &Sender<AgentRequest>,
    active: &AtomicBool,
    repaint: &egui::Context,
) {
    if peer_uid(&stream).ok() != Some(unsafe { libc::geteuid() }) {
        return;
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = match stream.try_clone() {
        Ok(stream) => std::io::BufReader::new(stream),
        Err(_) => return,
    };
    let hello = match read_frame(&mut reader, MAX_IPC_REQUEST_BYTES) {
        Ok(Some(hello)) => hello,
        _ => return,
    };
    let hello: IpcClientHello = match serde_json::from_value(hello) {
        Ok(hello) => hello,
        Err(_) => return,
    };
    if hello.protocol_version != IPC_PROTOCOL_VERSION {
        return;
    }
    let read_only = server_read_only || hello.read_only;
    let response = IpcServerHello {
        protocol_version: IPC_PROTOCOL_VERSION,
        session_id: session_id.into(),
        read_only,
    };
    if write_frame(&mut stream, &json!(response)).is_err() {
        return;
    }
    let _ = stream.set_read_timeout(None);
    loop {
        if !active.load(Ordering::Acquire) {
            return;
        }
        let request = match read_frame(&mut reader, MAX_IPC_REQUEST_BYTES) {
            Ok(Some(request)) => request,
            _ => return,
        };
        let envelope: CommandEnvelope = match serde_json::from_value(request) {
            Ok(envelope) => envelope,
            Err(error) => {
                let response = IpcResponse::from_result(Err(ControlError::new(
                    0,
                    "invalid_request",
                    error.to_string(),
                )));
                if write_frame(&mut stream, &json!(response)).is_err() {
                    return;
                }
                continue;
            }
        };
        let (response_sender, response_receiver) = mpsc::channel();
        if sender
            .send(AgentRequest {
                envelope,
                read_only,
                response: response_sender,
            })
            .is_err()
        {
            return;
        }
        repaint.request_repaint();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let response = match response_receiver.recv_timeout(Duration::from_secs(30)) {
            Ok(response) => response,
            Err(_) => IpcResponse::from_result(Err(ControlError::new(
                0,
                "gui_timeout",
                "GUI did not answer within 30 seconds",
            ))),
        };
        if write_frame(&mut stream, &json!(response)).is_err() {
            return;
        }
        if serde_json::to_string(&response).map_or(true, |text| text.len() > MAX_IPC_RESPONSE_BYTES)
        {
            return;
        }
    }
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &std::os::unix::net::UnixStream) -> std::io::Result<libc::uid_t> {
    use std::os::fd::AsRawFd;
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut _ as *mut _,
            &mut length,
        )
    };
    if result == 0 {
        Ok(credentials.uid)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn peer_uid(_stream: &std::os::unix::net::UnixStream) -> std::io::Result<libc::uid_t> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "peer credentials are unavailable on this Unix target",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use lumislice_control::{ControlResult, GuiSession, STATE_URI};

    #[test]
    fn same_user_handshake_forwards_versioned_commands() {
        let directory = tempfile::tempdir().unwrap();
        let endpoint = directory.path().join("agent.sock");
        let server =
            AgentIpc::spawn(Some(endpoint.clone()), false, &egui::Context::default()).unwrap();
        let dispatcher = std::thread::spawn(move || {
            let request = server.try_recv();
            let request = match request {
                Some(request) => request,
                None => {
                    for _ in 0..100 {
                        if let Some(request) = server.try_recv() {
                            return dispatch(request);
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    panic!("request was not delivered")
                }
            };
            dispatch(request)
        });
        fn dispatch(request: AgentRequest) {
            assert_eq!(request.envelope.command, "session.info");
            request
                .response
                .send(IpcResponse {
                    result: Some(ControlResult {
                        ok: true,
                        revision: 3,
                        operation_id: None,
                        result: json!({"backend": "gui"}),
                        state_uri: STATE_URI.into(),
                    }),
                    error: None,
                })
                .unwrap();
        }
        let mut client = GuiSession::connect(&endpoint, false).unwrap();
        let result = client
            .execute("session.info", json!({}), None, "test".into())
            .unwrap();
        assert_eq!(result.revision, 3);
        dispatcher.join().unwrap();
    }
}
