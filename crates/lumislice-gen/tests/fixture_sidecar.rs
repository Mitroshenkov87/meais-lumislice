use lumislice_gen_protocol::{
    decode_request, encode_line, ErrorCode, ErrorEvent, Event, Operation, ProgressEvent,
    ReadyEvent, Request, MAX_LINE_BYTES, PROTOCOL_VERSION,
};
use std::io::{self, BufRead, Write};
use std::time::Duration;

fn main() {
    let Some(mode) = std::env::args().nth(1) else {
        return;
    };
    match mode.as_str() {
        "sleep" => std::thread::sleep(Duration::from_secs(60)),
        "ignore-cancel" => {
            ready();
            let _ = read_run();
            std::thread::sleep(Duration::from_secs(60));
        }
        "orphan" => orphan(),
        "fragmented" => fragmented(),
        "stale" => stale(),
        "duplicate" => duplicate(),
        "eof" => {
            ready();
            let _ = read_run();
            std::process::exit(17);
        }
        "malformed-event" => {
            ready();
            let _ = read_run();
            io::stdout().write_all(b"{not-json}\n").unwrap();
        }
        "oversized-event" => {
            ready();
            let _ = read_run();
            let mut output = io::stdout();
            output.write_all(&vec![b'x'; MAX_LINE_BYTES + 1]).unwrap();
            output.write_all(b"\n").unwrap();
            output.flush().unwrap();
        }
        _ => std::process::exit(4),
    }
}

fn ready() {
    write_event(&Event::Ready(ReadyEvent {
        protocol: PROTOCOL_VERSION,
        backend: "fixture".into(),
        operations: Operation::ALL.to_vec(),
    }));
}

fn write_event(event: &Event) {
    let mut output = io::stdout();
    output
        .write_all(encode_line(event).unwrap().as_bytes())
        .unwrap();
    output.flush().unwrap();
}

fn read_run() -> lumislice_gen_protocol::RunRequest {
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).unwrap();
    match decode_request(line.trim_end().as_bytes()).unwrap() {
        Request::Run(run) => run,
        _ => std::process::exit(4),
    }
}

fn error(job_id: &str, seq: u64) -> Event {
    Event::Error(ErrorEvent {
        protocol: PROTOCOL_VERSION,
        job_id: job_id.into(),
        seq,
        code: ErrorCode::InferenceFailed,
        stage: "fixture".into(),
        retryable: true,
        message: "fixture failure".into(),
    })
}

fn fragmented() {
    let event = Event::Ready(ReadyEvent {
        protocol: PROTOCOL_VERSION,
        backend: "fixture".into(),
        operations: Operation::ALL.to_vec(),
    });
    write_fragments(&event);
    let run = read_run();
    write_fragments(&error(&run.job_id, 1));
    std::process::exit(2);
}

fn write_fragments(event: &Event) {
    let bytes = encode_line(event).unwrap().into_bytes();
    let mut output = io::stdout();
    for byte in bytes {
        output.write_all(&[byte]).unwrap();
        output.flush().unwrap();
        std::thread::sleep(Duration::from_micros(100));
    }
}

fn stale() {
    ready();
    let run = read_run();
    write_event(&Event::Progress(ProgressEvent {
        protocol: PROTOCOL_VERSION,
        job_id: "stale-job".into(),
        seq: 99,
        stage: "old".into(),
        completed: None,
        total: None,
        unit: None,
    }));
    write_event(&Event::Progress(ProgressEvent {
        protocol: PROTOCOL_VERSION,
        job_id: run.job_id.clone(),
        seq: 1,
        stage: "current".into(),
        completed: None,
        total: None,
        unit: None,
    }));
    write_event(&error(&run.job_id, 2));
    std::process::exit(2);
}

fn duplicate() {
    ready();
    let run = read_run();
    write_event(&error(&run.job_id, 1));
    write_event(&error(&run.job_id, 2));
    std::thread::sleep(Duration::from_millis(100));
    std::process::exit(2);
}

#[cfg(unix)]
fn orphan() {
    ready();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("sleep")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    eprintln!("grandchild={}", child.id());
    std::thread::sleep(Duration::from_secs(60));
    let _ = child.wait();
}

#[cfg(not(unix))]
fn orphan() {
    std::process::exit(4);
}
