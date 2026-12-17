use crate::{ControlError, ControlResult, HeadlessSession};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_OPERATIONS: usize = 8;
const MAX_EVENTS: usize = 2048;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
    Crashed,
    RevisionConflict,
}

impl OperationStatus {
    pub fn is_terminal(self) -> bool {
        self != Self::Running
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct OperationSnapshot {
    pub operation_id: String,
    pub command: String,
    pub status: OperationStatus,
    pub completed: Option<u64>,
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ControlResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ControlError>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ControlEvent {
    pub sequence: u64,
    pub operation_id: String,
    pub command: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

type ApplyOutcome = Box<dyn FnOnce(&mut HeadlessSession) -> Result<(), String> + Send>;
type CleanupOutcome = Box<dyn FnOnce() + Send>;

pub(crate) struct WorkerOutcome {
    pub result: Value,
    pub mutated: bool,
    pub apply: Option<ApplyOutcome>,
    pub cleanup: Option<CleanupOutcome>,
}

impl Drop for WorkerOutcome {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

pub(crate) struct CompletedOperation {
    pub operation_id: String,
    pub command: String,
    pub request_id: String,
    pub fingerprint: String,
    pub starting_revision: u64,
    pub outcome: Result<WorkerOutcome, ControlError>,
}

struct Operation {
    command: String,
    request_id: String,
    fingerprint: String,
    starting_revision: u64,
    status: OperationStatus,
    completed: Option<u64>,
    total: Option<u64>,
    cancel: Arc<AtomicBool>,
    receiver: Receiver<WorkerMessage>,
    started: Instant,
    timeout: Duration,
    result: Option<ControlResult>,
    error: Option<ControlError>,
}

enum WorkerMessage {
    Progress(u64, Option<u64>),
    Complete(Result<WorkerOutcome, String>),
    Crashed,
}

pub(crate) struct OperationRegistry {
    operations: HashMap<String, Operation>,
    events: VecDeque<ControlEvent>,
    next_id: u64,
    next_sequence: u64,
    default_timeout: Duration,
}

impl OperationRegistry {
    pub fn new(default_timeout: Duration) -> Self {
        Self {
            operations: HashMap::new(),
            events: VecDeque::new(),
            next_id: 1,
            next_sequence: 1,
            default_timeout,
        }
    }

    pub fn start(
        &mut self,
        revision: u64,
        command: &str,
        request_id: String,
        fingerprint: String,
        timeout: Option<Duration>,
        worker: impl FnOnce(Arc<AtomicBool>, Progress) -> Result<WorkerOutcome, String> + Send + 'static,
    ) -> Result<ControlResult, ControlError> {
        let running = self
            .operations
            .values()
            .filter(|operation| !operation.status.is_terminal())
            .count();
        if running >= MAX_OPERATIONS {
            return Err(ControlError::new(
                revision,
                "operation_limit",
                format!("At most {MAX_OPERATIONS} operations can run concurrently"),
            ));
        }
        let operation_id = format!("op-{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::channel();
        let progress = Progress { sender };
        let completion_sender = progress.sender.clone();
        let thread_operation_id = operation_id.clone();
        std::thread::Builder::new()
            .name(format!("lumislice-{thread_operation_id}"))
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| worker(worker_cancel, progress)));
                let message = match outcome {
                    Ok(result) => WorkerMessage::Complete(result),
                    Err(_) => WorkerMessage::Crashed,
                };
                let _ = completion_sender.send(message);
            })
            .map_err(|error| {
                ControlError::new(
                    revision,
                    "worker_start_failed",
                    format!("Cannot start supervised worker: {error}"),
                )
            })?;
        self.operations.insert(
            operation_id.clone(),
            Operation {
                command: command.into(),
                request_id,
                fingerprint,
                starting_revision: revision,
                status: OperationStatus::Running,
                completed: None,
                total: None,
                cancel,
                receiver,
                started: Instant::now(),
                timeout: timeout.unwrap_or(self.default_timeout),
                result: None,
                error: None,
            },
        );
        self.push_event(&operation_id, "started", None, None, Some(revision));
        Ok(ControlResult::operation(
            revision,
            operation_id,
            json!({"status": "running"}),
        ))
    }

    pub fn poll(&mut self, revision: u64) -> Vec<CompletedOperation> {
        let ids: Vec<String> = self.operations.keys().cloned().collect();
        let mut completed = Vec::new();
        for id in ids {
            let Some(operation) = self.operations.get_mut(&id) else {
                continue;
            };
            if operation.status != OperationStatus::Running {
                while operation.receiver.try_recv().is_ok() {}
                continue;
            }
            if operation.started.elapsed() >= operation.timeout {
                operation.cancel.store(true, Ordering::Relaxed);
                let error = ControlError::new(
                    revision,
                    "operation_timeout",
                    format!("Operation exceeded {} ms", operation.timeout.as_millis()),
                );
                operation.status = OperationStatus::TimedOut;
                operation.error = Some(error);
                record_event(
                    &mut self.events,
                    &mut self.next_sequence,
                    operation.command.clone(),
                    &id,
                    "timed_out",
                    (None, None),
                    Some(revision),
                );
                continue;
            }
            loop {
                match operation.receiver.try_recv() {
                    Ok(WorkerMessage::Progress(done, total)) => {
                        operation.completed = Some(done);
                        operation.total = total;
                        record_event(
                            &mut self.events,
                            &mut self.next_sequence,
                            operation.command.clone(),
                            &id,
                            "progress",
                            (Some(done), total),
                            Some(revision),
                        );
                    }
                    Ok(WorkerMessage::Complete(Ok(outcome))) => {
                        completed.push(CompletedOperation {
                            operation_id: id.clone(),
                            command: operation.command.clone(),
                            request_id: operation.request_id.clone(),
                            fingerprint: operation.fingerprint.clone(),
                            starting_revision: operation.starting_revision,
                            outcome: Ok(outcome),
                        });
                        break;
                    }
                    Ok(WorkerMessage::Complete(Err(message))) => {
                        let code = if operation.cancel.load(Ordering::Relaxed) {
                            "operation_cancelled"
                        } else {
                            "operation_failed"
                        };
                        let error = ControlError::new(revision, code, message);
                        operation.status = OperationStatus::Failed;
                        operation.error = Some(error);
                        record_event(
                            &mut self.events,
                            &mut self.next_sequence,
                            operation.command.clone(),
                            &id,
                            "failed",
                            (None, None),
                            Some(revision),
                        );
                        break;
                    }
                    Ok(WorkerMessage::Crashed) => {
                        operation.status = OperationStatus::Crashed;
                        operation.error = Some(ControlError::new(
                            revision,
                            "worker_crashed",
                            "The supervised worker panicked; session state was not changed",
                        ));
                        record_event(
                            &mut self.events,
                            &mut self.next_sequence,
                            operation.command.clone(),
                            &id,
                            "crashed",
                            (None, None),
                            Some(revision),
                        );
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        operation.status = OperationStatus::Crashed;
                        operation.error = Some(ControlError::new(
                            revision,
                            "worker_crashed",
                            "The supervised worker exited without a result; session state was not changed",
                        ));
                        record_event(
                            &mut self.events,
                            &mut self.next_sequence,
                            operation.command.clone(),
                            &id,
                            "crashed",
                            (None, None),
                            Some(revision),
                        );
                        break;
                    }
                }
            }
        }
        completed
    }

    pub fn finish(
        &mut self,
        id: &str,
        status: OperationStatus,
        result: Option<ControlResult>,
        error: Option<ControlError>,
        revision: u64,
    ) {
        if let Some(operation) = self.operations.get_mut(id) {
            if operation.status != OperationStatus::Running {
                return;
            }
            operation.status = status;
            operation.result = result;
            operation.error = error;
            record_event(
                &mut self.events,
                &mut self.next_sequence,
                operation.command.clone(),
                id,
                "finished",
                (None, None),
                Some(revision),
            );
        }
    }

    pub fn cancel(&mut self, id: &str, revision: u64) -> Result<OperationSnapshot, ControlError> {
        let operation = self.operations.get_mut(id).ok_or_else(|| {
            ControlError::new(revision, "unknown_operation", "Unknown operation_id")
        })?;
        if operation.status == OperationStatus::Running {
            operation.cancel.store(true, Ordering::Relaxed);
            operation.status = OperationStatus::Cancelled;
            operation.error = Some(ControlError::new(
                revision,
                "operation_cancelled",
                "Operation was cancelled; its result will not be applied",
            ));
            record_event(
                &mut self.events,
                &mut self.next_sequence,
                operation.command.clone(),
                id,
                "cancelled",
                (None, None),
                Some(revision),
            );
        }
        Ok(with_id(snapshot(operation), id))
    }

    pub fn cancel_all(&mut self, revision: u64) {
        let ids: Vec<String> = self.operations.keys().cloned().collect();
        for id in ids {
            let _ = self.cancel(&id, revision);
        }
    }

    pub fn snapshot(&self, id: &str, revision: u64) -> Result<OperationSnapshot, ControlError> {
        self.operations
            .get(id)
            .map(|operation| with_id(snapshot(operation), id))
            .ok_or_else(|| ControlError::new(revision, "unknown_operation", "Unknown operation_id"))
    }

    #[cfg(test)]
    pub fn is_running(&self, id: &str) -> bool {
        self.operations
            .get(id)
            .is_some_and(|operation| operation.status == OperationStatus::Running)
    }

    pub fn events(&self, after: u64, limit: usize) -> (Vec<ControlEvent>, bool) {
        let matching: Vec<_> = self
            .events
            .iter()
            .filter(|event| event.sequence > after)
            .cloned()
            .collect();
        let truncated = matching.len() > limit;
        let events = matching.into_iter().take(limit).collect();
        (events, truncated)
    }

    pub fn latest_sequence(&self) -> u64 {
        self.next_sequence.saturating_sub(1)
    }

    fn push_event(
        &mut self,
        operation_id: &str,
        kind: &str,
        completed: Option<u64>,
        total: Option<u64>,
        revision: Option<u64>,
    ) {
        let command = self
            .operations
            .get(operation_id)
            .map(|operation| operation.command.clone())
            .unwrap_or_default();
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);
        self.events.push_back(ControlEvent {
            sequence,
            operation_id: operation_id.into(),
            command,
            kind: kind.into(),
            completed,
            total,
            revision,
        });
        while self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
    }
}

#[derive(Clone)]
pub(crate) struct Progress {
    sender: Sender<WorkerMessage>,
}

impl Progress {
    pub fn report(&self, completed: u64, total: Option<u64>) {
        let _ = self.sender.send(WorkerMessage::Progress(completed, total));
    }

    pub fn check(&self, cancel: &AtomicBool) -> Result<(), String> {
        if cancel.load(Ordering::Relaxed) {
            Err("Operation cancelled".into())
        } else {
            Ok(())
        }
    }
}

fn record_event(
    events: &mut VecDeque<ControlEvent>,
    next_sequence: &mut u64,
    command: String,
    operation_id: &str,
    kind: &str,
    progress: (Option<u64>, Option<u64>),
    revision: Option<u64>,
) {
    let sequence = *next_sequence;
    *next_sequence = next_sequence.saturating_add(1);
    events.push_back(ControlEvent {
        sequence,
        operation_id: operation_id.into(),
        command,
        kind: kind.into(),
        completed: progress.0,
        total: progress.1,
        revision,
    });
    while events.len() > MAX_EVENTS {
        events.pop_front();
    }
}

fn snapshot(operation: &Operation) -> OperationSnapshot {
    OperationSnapshot {
        operation_id: String::new(),
        command: operation.command.clone(),
        status: operation.status,
        completed: operation.completed,
        total: operation.total,
        result: operation.result.clone(),
        error: operation.error.clone(),
    }
}

pub(crate) fn with_id(mut snapshot: OperationSnapshot, id: &str) -> OperationSnapshot {
    snapshot.operation_id = id.into();
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_cancel_timeout_and_panic_leave_operations_terminal() {
        let mut registry = OperationRegistry::new(Duration::from_secs(1));
        let started = registry
            .start(
                0,
                "test.progress",
                "one".into(),
                "fingerprint".into(),
                None,
                |_cancel, progress| {
                    progress.report(2, Some(4));
                    Ok(WorkerOutcome {
                        result: json!({"done": true}),
                        mutated: false,
                        apply: None,
                        cleanup: None,
                    })
                },
            )
            .unwrap();
        let _id = started.operation_id.unwrap();
        std::thread::sleep(Duration::from_millis(10));
        let completed = registry.poll(0);
        assert_eq!(completed.len(), 1);
        let (events, _) = registry.events(0, 100);
        assert!(events.iter().any(|event| event.completed == Some(2)));

        let cancelled = registry
            .start(
                0,
                "test.cancel",
                "two".into(),
                "two".into(),
                None,
                |cancel, _| {
                    while !cancel.load(Ordering::Relaxed) {
                        std::thread::yield_now();
                    }
                    Err("cancelled".into())
                },
            )
            .unwrap();
        let cancel_id = cancelled.operation_id.unwrap();
        registry.cancel(&cancel_id, 0).unwrap();
        assert_eq!(
            registry.snapshot(&cancel_id, 0).unwrap().status,
            OperationStatus::Cancelled
        );

        let timed_out = registry
            .start(
                0,
                "test.timeout",
                "three".into(),
                "three".into(),
                Some(Duration::ZERO),
                |_, _| {
                    Ok(WorkerOutcome {
                        result: json!({}),
                        mutated: false,
                        apply: None,
                        cleanup: None,
                    })
                },
            )
            .unwrap();
        let timeout_id = timed_out.operation_id.unwrap();
        registry.poll(0);
        assert_eq!(
            registry.snapshot(&timeout_id, 0).unwrap().status,
            OperationStatus::TimedOut
        );

        let crashed = registry
            .start(
                0,
                "test.crash",
                "four".into(),
                "four".into(),
                None,
                |_, _| panic!("test worker crash"),
            )
            .unwrap();
        let crash_id = crashed.operation_id.unwrap();
        for _ in 0..100 {
            if !registry.is_running(&crash_id) {
                break;
            }
            let completed = registry.poll(0);
            if completed.is_empty() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert_eq!(
            registry.snapshot(&crash_id, 0).unwrap().status,
            OperationStatus::Crashed
        );
    }
}
