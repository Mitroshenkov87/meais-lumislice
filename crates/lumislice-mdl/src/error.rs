use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid manifest: {0}")]
    Manifest(String),
    #[error("invalid signed index: {0}")]
    Index(String),
    #[error("invalid descriptor: {0}")]
    Descriptor(String),
    #[error("unsafe path {0:?}: paths must stay inside the model folder")]
    UnsafePath(String),
    #[error("unsafe download URL: {0}")]
    UnsafeUrl(String),
    #[error("download failed: {0}")]
    Download(String),
    #[error("cancelled")]
    Cancelled,
    #[error("hash mismatch for {path}: expected {expected}, got {actual}")]
    HashMismatch {
        path: PathBuf,
        expected: String,
        actual: String,
    },
    #[error("size mismatch for {path}: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        path: PathBuf,
        expected: u64,
        actual: u64,
    },
    #[error("conflicting sizes for shared blob {sha256}: {existing} and {requested}")]
    ConflictingSize {
        sha256: String,
        existing: u64,
        requested: u64,
    },
    #[error("timed out waiting for lock {0}")]
    LockTimeout(PathBuf),
    #[error("shared manifest conflict: {0}")]
    ManifestConflict(String),
    #[error("not enough free space: need {needed} bytes, have {available}")]
    InsufficientSpace { needed: u64, available: u64 },
    #[error("I/O at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON at {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

impl Error {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn json(path: impl Into<PathBuf>, source: serde_json::Error) -> Self {
        Self::Json {
            path: path.into(),
            source,
        }
    }

    /// MDL process exit code: 3 for cancellation and 2 for other failures.
    pub fn exit_code(&self) -> i32 {
        if matches!(self, Self::Cancelled) {
            3
        } else {
            2
        }
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
