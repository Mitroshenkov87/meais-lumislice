use image::ImageReader;
use lumislice_gen_protocol::{
    final_path, Artifact, ArtifactKind, DoneEvent, ErrorCode, ProtocolError, RunRequest,
};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct ArtifactLimits {
    pub max_bytes: u64,
    pub max_triangles: usize,
    pub max_decoded_pixels: u64,
}

impl Default for ArtifactLimits {
    fn default() -> Self {
        Self {
            max_bytes: 256 * 1024 * 1024,
            max_triangles: 10_000_000,
            max_decoded_pixels: 100_000_000,
        }
    }
}

pub fn publish_artifact<F>(
    partial: &str,
    kind: ArtifactKind,
    limits: ArtifactLimits,
    writer: F,
) -> Result<Artifact, ProtocolError>
where
    F: FnOnce(&mut File) -> Result<(), String>,
{
    let final_name = final_path(partial)?;
    let partial_path = Path::new(partial);
    let final_path = Path::new(&final_name);
    validate_output_location(partial_path, final_path)?;

    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options
            .open(partial_path)
            .map_err(|error| internal_io("open partial output", error))?;
        writer(&mut file).map_err(|message| {
            ProtocolError::new(
                ErrorCode::ArtifactInvalid,
                format!("artifact write failed: {message}"),
            )
        })?;
        file.sync_all()
            .map_err(|error| internal_io("flush partial output", error))?;
        drop(file);

        let artifact = inspect_artifact(partial_path, kind, limits)?;
        atomic_replace(partial_path, final_path)?;
        Ok(Artifact {
            path: final_name.clone(),
            ..artifact
        })
    })();

    if result.is_err() {
        let _ = fs::remove_file(partial_path);
    }
    result
}

fn validate_output_location(partial: &Path, final_path: &Path) -> Result<(), ProtocolError> {
    let parent = partial
        .parent()
        .ok_or_else(|| ProtocolError::new(ErrorCode::ArtifactInvalid, "output has no parent"))?;
    if final_path.parent() != Some(parent) || !parent.is_dir() {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "output parent must be an existing directory",
        ));
    }
    if fs::symlink_metadata(parent)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(true)
    {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "output parent cannot be a symlink",
        ));
    }
    for path in [partial, final_path] {
        match fs::symlink_metadata(path) {
            Ok(metadata) if !metadata.file_type().is_file() => {
                return Err(ProtocolError::new(
                    ErrorCode::ArtifactInvalid,
                    "output and partial paths must name regular files",
                ))
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(internal_io("inspect output path", error)),
        }
    }
    Ok(())
}

pub fn verify_done(
    request: &RunRequest,
    event: &DoneEvent,
    limits: ArtifactLimits,
) -> Result<(), ProtocolError> {
    if event.artifacts.len() != 1 {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "expected exactly one output artifact",
        ));
    }
    let artifact = &event.artifacts[0];
    let expected_path = request.output_final()?;
    let expected_kind = match request.op {
        lumislice_gen_protocol::Operation::Segment => ArtifactKind::Png,
        lumislice_gen_protocol::Operation::Reconstruct => ArtifactKind::Stl,
    };
    if artifact.path != expected_path || artifact.kind != expected_kind {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "sidecar returned an unexpected artifact path or type",
        ));
    }
    let actual = inspect_artifact(Path::new(&artifact.path), artifact.kind, limits)?;
    if actual.bytes != artifact.bytes || actual.sha256 != artifact.sha256 {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "artifact size or SHA-256 does not match the done event",
        ));
    }
    Ok(())
}

pub fn inspect_artifact(
    path: &Path,
    kind: ArtifactKind,
    limits: ArtifactLimits,
) -> Result<Artifact, ProtocolError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| internal_io("inspect artifact", error))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "artifact must be a regular non-symlink file",
        ));
    }
    if metadata.len() == 0 || metadata.len() > limits.max_bytes {
        return Err(ProtocolError::new(
            ErrorCode::ArtifactInvalid,
            "artifact size is zero or exceeds the configured limit",
        ));
    }

    match kind {
        ArtifactKind::Stl => {
            let file = File::open(path).map_err(|error| internal_io("open STL", error))?;
            let mesh = stl_io::read_stl(&mut BufReader::new(file))
                .map_err(|error| artifact_invalid(format!("invalid STL: {error}")))?;
            if mesh.faces.is_empty() || mesh.faces.len() > limits.max_triangles {
                return Err(artifact_invalid("STL triangle count is outside its limit"));
            }
            if mesh.vertices.iter().any(|vertex| {
                !vertex[0].is_finite() || !vertex[1].is_finite() || !vertex[2].is_finite()
            }) {
                return Err(artifact_invalid("STL contains non-finite vertices"));
            }
        }
        ArtifactKind::Png => {
            let reader = ImageReader::open(path)
                .map_err(|error| artifact_invalid(format!("invalid image: {error}")))?
                .with_guessed_format()
                .map_err(|error| artifact_invalid(format!("invalid image format: {error}")))?;
            if reader.format() != Some(image::ImageFormat::Png) {
                return Err(artifact_invalid("expected a PNG artifact"));
            }
            let (width, height) = reader
                .into_dimensions()
                .map_err(|error| artifact_invalid(format!("invalid PNG dimensions: {error}")))?;
            let pixels = u64::from(width)
                .checked_mul(u64::from(height))
                .ok_or_else(|| artifact_invalid("PNG dimensions overflow"))?;
            if width == 0 || height == 0 || pixels > limits.max_decoded_pixels {
                return Err(artifact_invalid("PNG dimensions are outside their limit"));
            }
            let image = ImageReader::open(path)
                .and_then(ImageReader::with_guessed_format)
                .map_err(|error| artifact_invalid(format!("cannot open PNG for reload: {error}")))?
                .decode()
                .map_err(|error| artifact_invalid(format!("cannot decode PNG: {error}")))?;
            if u64::from(image.width()) * u64::from(image.height()) != pixels {
                return Err(artifact_invalid("PNG dimensions changed while decoding"));
            }
            if !crate::alpha::has_valid_triposg_alpha(&image) {
                return Err(artifact_invalid(
                    "PNG alpha must fill at least 1% of both extreme TripoSG bins",
                ));
            }
        }
    }

    let (bytes, sha256) = hash_file(path)?;
    Ok(Artifact {
        kind,
        path: path.to_string_lossy().into_owned(),
        bytes,
        sha256,
    })
}

fn hash_file(path: &Path) -> Result<(u64, String), ProtocolError> {
    let mut file = File::open(path).map_err(|error| internal_io("open artifact hash", error))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| internal_io("read artifact hash", error))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        bytes = bytes
            .checked_add(count as u64)
            .ok_or_else(|| artifact_invalid("artifact size overflow"))?;
    }
    Ok((bytes, format!("{:x}", hasher.finalize())))
}

fn artifact_invalid(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::ArtifactInvalid, message)
}

fn internal_io(action: &str, error: io::Error) -> ProtocolError {
    ProtocolError::new(ErrorCode::Internal, format!("{action}: {error}"))
}

#[cfg(unix)]
fn atomic_replace(partial: &Path, final_path: &Path) -> Result<(), ProtocolError> {
    fs::rename(partial, final_path).map_err(|error| internal_io("publish artifact", error))?;
    if let Ok(parent) = File::open(final_path.parent().unwrap_or_else(|| Path::new("."))) {
        let _ = parent.sync_all();
    }
    Ok(())
}

#[cfg(windows)]
fn atomic_replace(partial: &Path, final_path: &Path) -> Result<(), ProtocolError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let source: Vec<u16> = partial.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = final_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(internal_io("publish artifact", io::Error::last_os_error()))
    } else {
        Ok(())
    }
}

#[allow(dead_code)]
fn _assert_cursor_is_used(_: Cursor<Vec<u8>>, _: PathBuf) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "lumislice-artifact-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn partial_is_hashed_reloaded_and_renamed() {
        let directory = temp_dir();
        let partial = directory.join("mesh.stl.partial");
        let artifact = publish_artifact(
            partial.to_str().unwrap(),
            ArtifactKind::Stl,
            ArtifactLimits::default(),
            |file| {
                let mut mesh = vec![0_u8; 84 + 50];
                mesh[80..84].copy_from_slice(&1_u32.to_le_bytes());
                file.write_all(&mesh).map_err(|error| error.to_string())
            },
        )
        .unwrap();
        assert!(!partial.exists());
        assert_eq!(artifact.bytes, 134);
        assert_eq!(artifact.sha256.len(), 64);
        inspect_artifact(
            Path::new(&artifact.path),
            ArtifactKind::Stl,
            ArtifactLimits::default(),
        )
        .unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn corrupt_partial_is_not_published() {
        let directory = temp_dir();
        let partial = directory.join("mesh.stl.partial");
        let error = publish_artifact(
            partial.to_str().unwrap(),
            ArtifactKind::Stl,
            ArtifactLimits::default(),
            |file| {
                file.write_all(b"not an stl")
                    .map_err(|error| error.to_string())
            },
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::ArtifactInvalid);
        assert!(!partial.exists());
        assert!(!directory.join("mesh.stl").exists());
        fs::remove_dir_all(directory).unwrap();
    }
}
