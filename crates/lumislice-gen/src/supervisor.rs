use crate::artifact::{verify_done, ArtifactLimits};
use crate::line::{read_line, LineRead};
use lumislice_gen_protocol::{
    decode_event, encode_line, ErrorCode, Event, EventDisposition, JobEventReducer, ProtocolError,
    Request, RunRequest,
};
use std::ffi::OsString;
use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct SidecarConfig {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub working_dir: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub stderr_limit: usize,
    pub channel_bound: usize,
    pub heartbeat: Duration,
    pub cancel_grace: Duration,
    pub artifact_limits: ArtifactLimits,
}

impl SidecarConfig {
    pub fn installed(executable_name: &str) -> io::Result<Self> {
        let current = std::env::current_exe()?;
        let directory = current.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "current executable has no parent")
        })?;
        let file_name = format!("{executable_name}{}", std::env::consts::EXE_SUFFIX);
        Ok(Self::base(directory.join(file_name)))
    }

    #[cfg(any(test, debug_assertions))]
    pub fn explicit(program: impl Into<PathBuf>) -> Self {
        Self::base(program.into())
    }

    fn base(program: PathBuf) -> Self {
        Self {
            program,
            args: vec![OsString::from("--stdio")],
            working_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            env: Vec::new(),
            stderr_limit: 64 * 1024,
            channel_bound: 64,
            heartbeat: Duration::from_secs(30),
            cancel_grace: Duration::from_millis(750),
            artifact_limits: ArtifactLimits::default(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn working_dir(mut self, directory: impl Into<PathBuf>) -> Self {
        self.working_dir = directory.into();
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn heartbeat(mut self, heartbeat: Duration) -> Self {
        self.heartbeat = heartbeat;
        self
    }

    pub fn cancel_grace(mut self, grace: Duration) -> Self {
        self.cancel_grace = grace;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisorError {
    pub code: ErrorCode,
    pub message: String,
}

impl SupervisorError {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn crashed(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::SidecarCrashed, message)
    }
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for SupervisorError {}

impl From<ProtocolError> for SupervisorError {
    fn from(error: ProtocolError) -> Self {
        Self::new(error.code, error.message)
    }
}

impl From<io::Error> for SupervisorError {
    fn from(error: io::Error) -> Self {
        Self::new(ErrorCode::Internal, error.to_string())
    }
}

#[derive(Debug)]
enum IoMessage {
    Timeout,
    Line(Vec<u8>),
    Oversized,
    ReadFailed(String),
    Eof,
}

#[derive(Debug, Default)]
struct StderrLog {
    bytes: Vec<u8>,
    truncated: bool,
}

#[derive(Debug)]
pub struct Sidecar {
    child: Child,
    stdin: Option<ChildStdin>,
    receiver: Receiver<IoMessage>,
    stderr: Arc<Mutex<StderrLog>>,
    config: SidecarConfig,
    active_run: Option<RunRequest>,
    reducer: Option<JobEventReducer>,
    terminal: Option<Event>,
    process: ProcessCleanup,
}

impl Sidecar {
    pub fn spawn(config: SidecarConfig) -> Result<Self, SupervisorError> {
        if config.channel_bound == 0 || config.channel_bound > 4096 {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "channel_bound must be in 1..=4096",
            ));
        }
        if config.stderr_limit > 1024 * 1024 {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "stderr_limit cannot exceed 1 MiB",
            ));
        }
        if config.heartbeat.is_zero() || config.cancel_grace.is_zero() {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "heartbeat and cancellation grace must be positive",
            ));
        }

        let mut command = Command::new(&config.program);
        command
            .args(&config.args)
            .current_dir(&config.working_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("HF_HUB_OFFLINE", "1")
            .env("TRANSFORMERS_OFFLINE", "1")
            .env("HF_DATASETS_OFFLINE", "1")
            .env_remove("HF_TOKEN")
            .env_remove("HUGGING_FACE_HUB_TOKEN")
            .env_remove("HUGGINGFACE_TOKEN");
        command.envs(config.env.iter().cloned());
        let mut process = ProcessCleanup::configure(&mut command)?;
        let mut child = command
            .spawn()
            .map_err(|error| SupervisorError::crashed(format!("cannot spawn sidecar: {error}")))?;
        #[cfg(unix)]
        process.set_pid(child.id());
        if let Err(error) = process.attach(&child) {
            process.kill();
            let _ = child.kill();
            let _ = child.wait();
            return Err(SupervisorError::crashed(format!(
                "cannot attach sidecar to process cleanup: {error}"
            )));
        }

        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SupervisorError::crashed("sidecar stdout was not piped"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| SupervisorError::crashed("sidecar stderr was not piped"))?;
        let (sender, receiver) = mpsc::sync_channel(config.channel_bound);
        thread::Builder::new()
            .name("lumislice-gen-stdout".into())
            .spawn(move || stdout_reader(stdout, sender))
            .map_err(|error| SupervisorError::new(ErrorCode::Internal, error.to_string()))?;
        let stderr_log = Arc::new(Mutex::new(StderrLog::default()));
        let stderr_writer = Arc::clone(&stderr_log);
        let stderr_limit = config.stderr_limit;
        thread::Builder::new()
            .name("lumislice-gen-stderr".into())
            .spawn(move || stderr_reader(stderr, stderr_writer, stderr_limit))
            .map_err(|error| SupervisorError::new(ErrorCode::Internal, error.to_string()))?;

        Ok(Self {
            child,
            stdin,
            receiver,
            stderr: stderr_log,
            config,
            active_run: None,
            reducer: None,
            terminal: None,
            process,
        })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn send(&mut self, request: &Request) -> Result<(), SupervisorError> {
        request.validate()?;
        if matches!(request, Request::Run(_)) && self.active_run.is_some() {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "only one active run is allowed",
            ));
        }
        if self.terminal.is_some() {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "sidecar already reached a terminal event",
            ));
        }
        let line = encode_line(request)?;
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| SupervisorError::crashed("sidecar stdin is closed"))?;
        stdin
            .write_all(line.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|error| SupervisorError::crashed(format!("cannot write request: {error}")))?;
        if let Request::Run(run) = request {
            self.reducer = Some(JobEventReducer::new(&run.job_id));
            self.active_run = Some(run.clone());
        }
        Ok(())
    }

    pub fn next_event(&mut self) -> Result<Event, SupervisorError> {
        self.next_event_inner(self.config.heartbeat, true)
            .map(|event| event.expect("fatal timeout cannot return without an event"))
    }

    pub fn poll_event(&mut self, timeout: Duration) -> Result<Option<Event>, SupervisorError> {
        self.next_event_inner(timeout, false)
    }

    fn next_event_inner(
        &mut self,
        timeout: Duration,
        timeout_is_fatal: bool,
    ) -> Result<Option<Event>, SupervisorError> {
        if self.terminal.is_some() {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "terminal event was already returned; call wait",
            ));
        }
        loop {
            match self.receive(timeout)? {
                IoMessage::Timeout if !timeout_is_fatal => return Ok(None),
                IoMessage::Timeout => {
                    self.kill();
                    return Err(SupervisorError::crashed(format!(
                        "sidecar heartbeat expired after {timeout:?}"
                    )));
                }
                IoMessage::Line(line) => {
                    let event = decode_event(&line).map_err(|error| {
                        SupervisorError::crashed(format!("invalid sidecar event: {error}"))
                    })?;
                    if let Some(event) = self.accept_event(event)? {
                        return Ok(Some(event));
                    }
                }
                IoMessage::Oversized => {
                    self.kill();
                    return Err(SupervisorError::crashed(
                        "sidecar emitted an oversized line",
                    ));
                }
                IoMessage::ReadFailed(error) => {
                    self.kill();
                    return Err(SupervisorError::crashed(format!(
                        "sidecar stdout read failed: {error}"
                    )));
                }
                IoMessage::Eof => {
                    let status = self.wait_for_exit(self.config.heartbeat)?;
                    return Err(SupervisorError::crashed(format!(
                        "sidecar reached EOF before a terminal event ({status})"
                    )));
                }
            }
        }
    }

    fn accept_event(&mut self, event: Event) -> Result<Option<Event>, SupervisorError> {
        if let Some(reducer) = &mut self.reducer {
            match reducer.accept(&event)? {
                EventDisposition::Accepted => {}
                EventDisposition::StaleJob => return Ok(None),
            }
        } else if event.job_id().is_some() {
            return Ok(None);
        }

        if event.is_terminal() {
            if let (Some(request), Event::Done(done)) = (&self.active_run, &event) {
                verify_done(request, done, self.config.artifact_limits).map_err(|error| {
                    self.kill();
                    SupervisorError::from(error)
                })?;
            }
            self.terminal = Some(event.clone());
            self.active_run = None;
        }
        Ok(Some(event))
    }

    fn receive(&mut self, timeout: Duration) -> Result<IoMessage, SupervisorError> {
        match self.receiver.recv_timeout(timeout) {
            Ok(message) => Ok(message),
            Err(RecvTimeoutError::Timeout) => Ok(IoMessage::Timeout),
            Err(RecvTimeoutError::Disconnected) => {
                self.kill();
                Err(SupervisorError::crashed("sidecar reader disconnected"))
            }
        }
    }

    pub fn cancel_and_wait(&mut self, job_id: &str) -> Result<Event, SupervisorError> {
        if let Some(terminal) = &self.terminal {
            return Ok(terminal.clone());
        }
        if self.active_run.as_ref().map(|run| run.job_id.as_str()) != Some(job_id) {
            return Err(SupervisorError::new(
                ErrorCode::InvalidRequest,
                "cancellation job_id is not active",
            ));
        }
        self.send(&Request::Cancel(lumislice_gen_protocol::CancelRequest {
            protocol: lumislice_gen_protocol::PROTOCOL_VERSION,
            job_id: job_id.to_owned(),
        }))?;

        let deadline = Instant::now() + self.config.cancel_grace;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.kill();
                return Err(SupervisorError::new(
                    ErrorCode::Cancelled,
                    "cancellation grace expired; sidecar process tree was killed",
                ));
            }
            match self.receive(remaining.min(self.config.heartbeat))? {
                IoMessage::Timeout => continue,
                IoMessage::Line(line) => {
                    let event = decode_event(&line).map_err(|error| {
                        SupervisorError::crashed(format!("invalid sidecar event: {error}"))
                    })?;
                    if let Some(event) = self.accept_event(event)? {
                        if event.is_terminal() {
                            self.wait()?;
                            return Ok(event);
                        }
                    }
                }
                IoMessage::Oversized => {
                    self.kill();
                    return Err(SupervisorError::crashed("oversized event during cancel"));
                }
                IoMessage::ReadFailed(error) => {
                    self.kill();
                    return Err(SupervisorError::crashed(error));
                }
                IoMessage::Eof => {
                    self.wait_for_exit(remaining)?;
                    return Err(SupervisorError::crashed(
                        "sidecar exited without a cancellation terminal event",
                    ));
                }
            }
        }
    }

    pub fn wait(&mut self) -> Result<ExitStatus, SupervisorError> {
        let terminal = self.terminal.clone().ok_or_else(|| {
            SupervisorError::new(
                ErrorCode::InvalidRequest,
                "cannot wait before receiving a terminal event",
            )
        })?;
        let deadline = Instant::now() + self.config.heartbeat;
        loop {
            if let Some(status) = self.child.try_wait().map_err(|error| {
                SupervisorError::crashed(format!("cannot query sidecar exit: {error}"))
            })? {
                return self.validate_exit(status, &terminal);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.kill();
                return Err(SupervisorError::crashed(
                    "sidecar did not exit after its terminal event",
                ));
            }
            match self.receive(remaining)? {
                IoMessage::Timeout => continue,
                IoMessage::Line(line) => {
                    let event = decode_event(&line).map_err(|error| {
                        SupervisorError::crashed(format!("invalid trailing event: {error}"))
                    })?;
                    if let Some(reducer) = &mut self.reducer {
                        match reducer.accept(&event) {
                            Ok(EventDisposition::Accepted | EventDisposition::StaleJob) => {}
                            Err(error) => {
                                self.kill();
                                return Err(error.into());
                            }
                        }
                    } else if event.job_id().is_some() {
                        continue;
                    }
                }
                IoMessage::Oversized => {
                    self.kill();
                    return Err(SupervisorError::crashed(
                        "oversized event after terminal event",
                    ));
                }
                IoMessage::ReadFailed(error) => {
                    self.kill();
                    return Err(SupervisorError::crashed(error));
                }
                IoMessage::Eof => {
                    let status = self.wait_for_exit(remaining)?;
                    return self.validate_exit(status, &terminal);
                }
            }
        }
    }

    fn validate_exit(
        &self,
        status: ExitStatus,
        terminal: &Event,
    ) -> Result<ExitStatus, SupervisorError> {
        let expected = match terminal {
            Event::Done(_) => 0,
            Event::Error(error) if error.code == ErrorCode::Cancelled => 3,
            Event::Error(_) => 2,
            _ => 4,
        };
        if status.code() == Some(expected) {
            Ok(status)
        } else {
            Err(SupervisorError::crashed(format!(
                "sidecar exit {status} does not match terminal event (expected {expected})"
            )))
        }
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> Result<ExitStatus, SupervisorError> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().map_err(|error| {
                SupervisorError::crashed(format!("cannot wait for sidecar: {error}"))
            })? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                self.kill();
                return Err(SupervisorError::crashed("sidecar did not exit after EOF"));
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub fn kill(&mut self) {
        self.process.kill();
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stdin.take();
    }

    pub fn stderr(&self) -> String {
        let log = self
            .stderr
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut text = String::from_utf8_lossy(&log.bytes).into_owned();
        if log.truncated {
            text.push_str("\n[stderr truncated]");
        }
        text
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        match self.child.try_wait() {
            Ok(Some(_)) => {}
            _ => self.kill(),
        }
        self.stdin.take();
    }
}

fn stdout_reader(stdout: impl Read, sender: SyncSender<IoMessage>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let message = match read_line(&mut reader) {
            Ok(LineRead::Line(line)) => IoMessage::Line(line),
            Ok(LineRead::Oversized) => IoMessage::Oversized,
            Ok(LineRead::Eof) => {
                let _ = sender.send(IoMessage::Eof);
                return;
            }
            Err(error) => IoMessage::ReadFailed(error.to_string()),
        };
        let terminal = matches!(message, IoMessage::ReadFailed(_));
        if sender.send(message).is_err() || terminal {
            return;
        }
    }
}

fn stderr_reader(stderr: impl Read, log: Arc<Mutex<StderrLog>>, limit: usize) {
    let mut reader = BufReader::new(stderr);
    let mut buffer = [0_u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(count) => {
                let mut log = log.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let remaining = limit.saturating_sub(log.bytes.len());
                log.bytes.extend_from_slice(&buffer[..count.min(remaining)]);
                log.truncated |= count > remaining;
            }
        }
    }
}

#[derive(Debug)]
pub(crate) struct ProcessCleanup {
    #[cfg(unix)]
    pid: u32,
    #[cfg(windows)]
    job: windows_job::Job,
}

impl ProcessCleanup {
    pub(crate) fn configure(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                command.pre_exec(|| {
                    if libc::setpgid(0, 0) == 0 {
                        Ok(())
                    } else {
                        Err(io::Error::last_os_error())
                    }
                });
            }
            Ok(Self { pid: 0 })
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
            command.creation_flags(CREATE_NO_WINDOW);
            Ok(Self {
                job: windows_job::Job::new()?,
            })
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = command;
            Ok(Self {})
        }
    }

    pub(crate) fn attach(&self, child: &Child) -> io::Result<()> {
        #[cfg(unix)]
        {
            let _ = child;
            Ok(())
        }
        #[cfg(windows)]
        {
            self.job.assign(child)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = child;
            Ok(())
        }
    }

    pub(crate) fn kill(&self) {
        #[cfg(unix)]
        {
            if self.pid != 0 {
                unsafe {
                    libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL);
                }
            }
        }
        #[cfg(windows)]
        {
            self.job.kill();
        }
    }
}

#[cfg(unix)]
impl ProcessCleanup {
    pub(crate) fn set_pid(&mut self, pid: u32) {
        self.pid = pid;
    }
}

#[cfg(windows)]
mod windows_job {
    use std::io;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    #[derive(Debug)]
    pub struct Job(HANDLE);

    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new() -> io::Result<Self> {
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(job);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let result = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if result == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub fn assign(&self, child: &Child) -> io::Result<()> {
            let result =
                unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
            if result == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }

        pub fn kill(&self) {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[allow(dead_code)]
fn _path_is_used(_: &Path) {}
