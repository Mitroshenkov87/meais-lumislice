use crate::line::{read_line, LineRead};
use lumislice_gen_protocol::{
    decode_request, encode_line, CapabilitiesEvent, ErrorCode, ErrorEvent, Event, ProgressEvent,
    ProtocolError, ReadyEvent, Request, PROTOCOL_VERSION,
};
use std::io::{self, BufWriter, Write};
#[cfg(feature = "mock")]
use std::sync::mpsc::RecvTimeoutError;
#[cfg(feature = "lux3d")]
use std::sync::mpsc::TryRecvError;
use std::sync::mpsc::{Receiver, SyncSender};
use std::thread;
#[cfg(feature = "mock")]
use std::time::Duration;

pub(crate) const EXIT_SUCCESS: i32 = 0;
pub(crate) const EXIT_OPERATION_FAILURE: i32 = 2;
pub(crate) const EXIT_CANCELLED: i32 = 3;
pub(crate) const EXIT_PROTOCOL_FAILURE: i32 = 4;

pub(crate) enum Incoming {
    Request(Request),
    Invalid(ProtocolError),
    Eof,
}

pub(crate) fn spawn_request_reader() -> Option<Receiver<Incoming>> {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<Incoming>(32);
    thread::Builder::new()
        .name("lumislice-gen-stdin".into())
        .spawn(move || request_reader(sender))
        .ok()?;
    Some(receiver)
}

fn request_reader(sender: SyncSender<Incoming>) {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    loop {
        let incoming = match read_line(&mut input) {
            Ok(LineRead::Line(line)) => match decode_request(&line) {
                Ok(request) => Incoming::Request(request),
                Err(error) => Incoming::Invalid(error),
            },
            Ok(LineRead::Oversized) => Incoming::Invalid(ProtocolError::new(
                ErrorCode::InvalidRequest,
                "request line exceeds 1 MiB",
            )),
            Ok(LineRead::Eof) => {
                let _ = sender.send(Incoming::Eof);
                return;
            }
            Err(error) => Incoming::Invalid(ProtocolError::new(
                ErrorCode::InvalidRequest,
                format!("stdin read failed: {error}"),
            )),
        };
        if sender.send(incoming).is_err() {
            return;
        }
    }
}

pub(crate) struct Emitter {
    output: BufWriter<io::Stdout>,
}

impl Emitter {
    pub(crate) fn new() -> Self {
        Self {
            output: BufWriter::new(io::stdout()),
        }
    }

    pub(crate) fn emit(&mut self, event: &Event) -> Result<(), ProtocolError> {
        event.validate()?;
        self.output
            .write_all(encode_line(event)?.as_bytes())
            .and_then(|()| self.output.flush())
            .map_err(|error| ProtocolError::new(ErrorCode::Internal, error.to_string()))
    }

    pub(crate) fn ready(&mut self, backend: &str) -> Result<(), ProtocolError> {
        self.emit(&Event::Ready(ReadyEvent {
            protocol: PROTOCOL_VERSION,
            backend: backend.into(),
            operations: lumislice_gen_protocol::Operation::ALL.to_vec(),
        }))
    }

    pub(crate) fn capabilities(
        &mut self,
        backend: &str,
        device: &str,
        features: Vec<String>,
    ) -> Result<(), ProtocolError> {
        self.emit(&Event::Capabilities(CapabilitiesEvent {
            protocol: PROTOCOL_VERSION,
            backend: backend.into(),
            device: device.into(),
            features,
            operations: lumislice_gen_protocol::Operation::ALL.to_vec(),
        }))
    }

    pub(crate) fn progress(
        &mut self,
        job_id: &str,
        seq: u64,
        stage: &str,
    ) -> Result<(), ProtocolError> {
        self.emit(&Event::Progress(ProgressEvent {
            protocol: PROTOCOL_VERSION,
            job_id: job_id.to_owned(),
            seq,
            stage: stage.to_owned(),
            completed: None,
            total: None,
            unit: None,
        }))
    }

    pub(crate) fn error(
        &mut self,
        job_id: &str,
        seq: u64,
        code: ErrorCode,
        stage: &str,
        retryable: bool,
        message: &str,
    ) -> Result<(), ProtocolError> {
        self.emit(&Event::Error(ErrorEvent {
            protocol: PROTOCOL_VERSION,
            job_id: job_id.to_owned(),
            seq,
            code,
            stage: stage.to_owned(),
            retryable,
            message: message.to_owned(),
        }))
    }

    pub(crate) fn protocol_error(&mut self, error: &ProtocolError) -> Result<(), ProtocolError> {
        self.error("protocol", 1, error.code, "protocol", false, &error.message)
    }
}

pub(crate) enum Control {
    Continue,
    Cancelled,
    Protocol(ProtocolError),
    Io,
}

pub(crate) fn handle_incoming(
    incoming: Incoming,
    emitter: &mut Emitter,
    job_id: &str,
    backend: &str,
    device: &str,
    features: &[String],
) -> Control {
    match incoming {
        Incoming::Request(Request::Cancel(cancel)) if cancel.job_id == job_id => Control::Cancelled,
        Incoming::Request(Request::Cancel(_)) => Control::Continue,
        Incoming::Request(Request::Capabilities(_)) => {
            match emitter.capabilities(backend, device, features.to_vec()) {
                Ok(()) => Control::Continue,
                Err(_) => Control::Io,
            }
        }
        Incoming::Request(Request::Run(other)) => {
            match emitter.error(
                &other.job_id,
                1,
                ErrorCode::InvalidRequest,
                "schedule",
                false,
                "another generation job is already active",
            ) {
                Ok(()) => Control::Continue,
                Err(_) => Control::Io,
            }
        }
        Incoming::Invalid(error) => Control::Protocol(error),
        Incoming::Eof => Control::Cancelled,
    }
}

#[cfg(feature = "lux3d")]
pub(crate) fn checkpoint(
    receiver: &Receiver<Incoming>,
    emitter: &mut Emitter,
    job_id: &str,
    backend: &str,
    device: &str,
    features: &[String],
) -> Control {
    loop {
        match receiver.try_recv() {
            Ok(incoming) => {
                let control = handle_incoming(incoming, emitter, job_id, backend, device, features);
                if !matches!(control, Control::Continue) {
                    return control;
                }
            }
            Err(TryRecvError::Empty) => return Control::Continue,
            Err(TryRecvError::Disconnected) => return Control::Cancelled,
        }
    }
}

#[cfg(feature = "mock")]
pub(crate) fn wait_delay(
    receiver: &Receiver<Incoming>,
    emitter: &mut Emitter,
    job_id: &str,
    backend: &str,
    device: &str,
    features: &[String],
    delay: Duration,
) -> Control {
    match receiver.recv_timeout(delay) {
        Ok(incoming) => handle_incoming(incoming, emitter, job_id, backend, device, features),
        Err(RecvTimeoutError::Disconnected) => Control::Cancelled,
        Err(RecvTimeoutError::Timeout) => Control::Continue,
    }
}
