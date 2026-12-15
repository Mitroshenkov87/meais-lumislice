use crate::alpha::{has_valid_triposg_alpha, prepare_triposg_alpha};
use crate::artifact::{publish_artifact, ArtifactLimits};
use crate::stdio::{
    checkpoint, spawn_request_reader, Control, Emitter, Incoming, EXIT_CANCELLED,
    EXIT_OPERATION_FAILURE, EXIT_PROTOCOL_FAILURE, EXIT_SUCCESS,
};
use candle_core::Device;
use image::{DynamicImage, ImageFormat, RgbaImage};
use lumislice_gen_protocol::{
    ArtifactKind, DoneEvent, ErrorCode, Event, Operation, Params, ProtocolError, Request,
    RunRequest,
};
use lux3d_core::runtime::{Rmbg2Model, TripoSgMeshBuffers, TripoSgPipeline, TripoSgRunOptions};
use lux3d_core::{Lux3dError, ModelAssetOptions};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::Receiver;

#[cfg(all(feature = "lux3d-cuda", feature = "lux3d-vulkan"))]
compile_error!("lux3d-cuda and lux3d-vulkan select different sidecar backends; build only one");

const BACKEND: &str = "lux3d";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealError {
    pub code: ErrorCode,
    pub stage: String,
    pub retryable: bool,
    pub message: String,
}

impl RealError {
    fn new(
        code: ErrorCode,
        stage: impl Into<String>,
        retryable: bool,
        message: impl Into<String>,
    ) -> Self {
        let message = message.into().replace(['\n', '\r', '\0'], " ");
        Self {
            code,
            stage: stage.into(),
            retryable,
            message: message.chars().take(4096).collect(),
        }
    }

    fn invalid_image(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidImage, "decode", false, message)
    }

    fn internal(stage: &str, message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, stage, false, message)
    }
}

impl fmt::Display for RealError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.stage, self.message)
    }
}

impl std::error::Error for RealError {}

pub struct Lux3dBackend {
    device: Device,
}

impl Lux3dBackend {
    pub fn new() -> Result<Self, RealError> {
        #[cfg(feature = "lux3d-cuda")]
        let device = Device::new_cuda(0);
        #[cfg(all(feature = "lux3d-vulkan", not(feature = "lux3d-cuda")))]
        let device = Device::new_vulkan(0);
        #[cfg(not(any(feature = "lux3d-cuda", feature = "lux3d-vulkan")))]
        let device = Ok::<Device, candle_core::Error>(Device::Cpu);
        let device = device.map_err(|error| {
            RealError::new(
                ErrorCode::BackendUnavailable,
                "initialize",
                true,
                format!("cannot initialize the {} device: {error}", device_kind()),
            )
        })?;
        Ok(Self { device })
    }

    pub fn device_name(&self) -> String {
        #[cfg(feature = "lux3d-cuda")]
        {
            if let Ok(cuda) = self.device.as_cuda_device() {
                let context = cuda.cuda_stream().context();
                if let Ok(name) = context.name() {
                    return format!("cuda:0 ({name})");
                }
            }
            return "cuda:0".into();
        }
        #[cfg(all(feature = "lux3d-vulkan", not(feature = "lux3d-cuda")))]
        {
            if let Ok(vulkan) = self.device.as_vulkan_device() {
                return format!("vulkan:0 ({})", vulkan.physical_device_name());
            }
            return "vulkan:0".into();
        }
        #[cfg(not(any(feature = "lux3d-cuda", feature = "lux3d-vulkan")))]
        {
            "cpu".into()
        }
    }

    pub fn segment(
        &self,
        source: &DynamicImage,
        model_path: &Path,
    ) -> Result<SegmentOutcome, RealError> {
        self.segment_with_stage(source, model_path, |_| Ok(()))
    }

    pub fn segment_with_stage<F>(
        &self,
        source: &DynamicImage,
        model_path: &Path,
        mut stage: F,
    ) -> Result<SegmentOutcome, RealError>
    where
        F: FnMut(&str) -> Result<(), RealError>,
    {
        if has_valid_triposg_alpha(source) {
            return Ok(SegmentOutcome::Existing(source.to_rgba8()));
        }
        stage("load_model")?;
        require_regular_file(model_path, "BiRefNet")?;
        let model = Rmbg2Model::load_from_path(model_path, &self.device)
            .map_err(|error| model_error("BiRefNet", error))?;
        stage("segment")?;
        let rgba = model.alpha_mask(&source.to_rgb8()).map_err(|error| {
            inference_error("segment", format!("BiRefNet alpha_mask failed: {error}"))
        })?;
        let rgba = prepare_triposg_alpha(&rgba).map_err(|error| {
            RealError::new(ErrorCode::InferenceFailed, "segment", false, error.0)
        })?;
        Ok(SegmentOutcome::Segmented(rgba))
    }

    pub fn reconstruct<F>(
        &self,
        source: &Path,
        model_path: &Path,
        params: &Params,
        mut stage: F,
    ) -> Result<TripoSgMeshBuffers, RealError>
    where
        F: FnMut(&str) -> Result<(), RealError>,
    {
        stage("decode")?;
        let options = triposg_options(params);
        options.validate().map_err(|error| {
            RealError::new(
                ErrorCode::InvalidRequest,
                "reconstruct",
                false,
                format!("invalid TripoSG run options: {error}"),
            )
        })?;
        let image = load_image(source)?;
        if !has_valid_triposg_alpha(&image) {
            return Err(RealError::invalid_image(
                "TripoSG input lacks valid alpha; run BiRefNet segment first (opaque RGBA does not skip segmentation)",
            ));
        }

        stage("load_model")?;
        require_regular_file(model_path, "TripoSG")?;
        let pipeline = TripoSgPipeline::load(ModelAssetOptions {
            canonical_dir: Some(model_path.to_path_buf()),
            cache_dir: None,
        })
        .map_err(|error| model_error("TripoSG", error))?;

        stage("preprocess")?;
        let prepared = pipeline
            .prepare_inputs_from_path(source, &self.device)
            .map_err(|error| inference_error("preprocess", error))?;

        stage("condition")?;
        let image_embeds = pipeline
            .image_embeds(&prepared.pixel_values)
            .map_err(|error| inference_error("condition", error))?;

        stage("reconstruct")?;
        let latents_init =
            TripoSgPipeline::sample_latents(options.seed, options.num_tokens, 64, &self.device)
                .map_err(|error| inference_error("reconstruct", error))?;
        let latents = pipeline
            .infer_with_latents(&image_embeds, &latents_init, &options)
            .map_err(|error| inference_error("reconstruct", error))?;

        stage("extract_mesh")?;
        pipeline
            .extract_mesh(&latents, &options)
            .map_err(|error| inference_error("extract_mesh", error))
    }

    pub fn write_stl(
        &self,
        mesh: &TripoSgMeshBuffers,
        output: &mut fs::File,
    ) -> Result<(), RealError> {
        let vertices = mesh
            .vertices
            .to_device(&Device::Cpu)
            .and_then(|tensor| tensor.to_vec2::<f32>())
            .map_err(|error| inference_error("export", error))?;
        let faces = mesh
            .faces
            .to_device(&Device::Cpu)
            .and_then(|tensor| tensor.to_vec2::<i64>())
            .map_err(|error| inference_error("export", error))?;
        write_binary_stl(output, &vertices, &faces)
            .map_err(|message| RealError::new(ErrorCode::ArtifactInvalid, "export", false, message))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentOutcome {
    Existing(RgbaImage),
    Segmented(RgbaImage),
}

impl SegmentOutcome {
    pub fn into_image(self) -> RgbaImage {
        match self {
            Self::Existing(image) | Self::Segmented(image) => image,
        }
    }

    pub const fn used_existing_alpha(&self) -> bool {
        matches!(self, Self::Existing(_))
    }
}

pub fn load_image(path: &Path) -> Result<DynamicImage, RealError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() && !metadata.file_type().is_symlink() => {}
        _ => {
            return Err(RealError::invalid_image(
                "input image is missing or is not a regular non-symlink file",
            ));
        }
    }
    let reader = image::ImageReader::open(path)
        .map_err(|error| RealError::invalid_image(format!("cannot open input image: {error}")))?
        .with_guessed_format()
        .map_err(|error| RealError::invalid_image(format!("cannot detect input image: {error}")))?;
    let (width, height) = reader.into_dimensions().map_err(|error| {
        RealError::invalid_image(format!("cannot read input dimensions: {error}"))
    })?;
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| RealError::invalid_image("input dimensions overflow"))?;
    if width == 0 || height == 0 || pixels > ArtifactLimits::default().max_decoded_pixels {
        return Err(RealError::invalid_image(
            "input dimensions exceed the configured limit",
        ));
    }
    image::open(path)
        .map_err(|error| RealError::invalid_image(format!("cannot decode input image: {error}")))
}

pub fn triposg_options(params: &Params) -> TripoSgRunOptions {
    TripoSgRunOptions {
        steps: params.steps as usize,
        guidance_scale: params.guidance_scale as f32,
        seed: params.seed,
        num_tokens: params.num_tokens as usize,
        dense_octree_depth: params.dense_octree_depth,
        hierarchical_octree_depth: params.hierarchical_octree_depth,
        use_flash_decoder: true,
        flash_octree_depth: params.hierarchical_octree_depth,
        query_chunk_size: params.query_chunk_size as usize,
        timesteps: None,
        bounds: None,
        faces: Some(params.target_faces as usize),
    }
}

pub fn build_features() -> Vec<String> {
    let mut features = vec!["lux3d".to_owned()];
    if cfg!(feature = "mock") {
        features.push("mock".into());
    }
    if cfg!(feature = "lux3d-vulkan") {
        features.push("lux3d-vulkan".into());
    }
    if cfg!(feature = "lux3d-cuda") {
        features.push("lux3d-cuda".into());
    }
    if !cfg!(any(feature = "lux3d-vulkan", feature = "lux3d-cuda")) {
        features.push("cpu".into());
    }
    features
}

const fn device_kind() -> &'static str {
    if cfg!(feature = "lux3d-cuda") {
        "CUDA"
    } else if cfg!(feature = "lux3d-vulkan") {
        "Vulkan"
    } else {
        "CPU"
    }
}

fn require_regular_file(path: &Path, label: &str) -> Result<(), RealError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() && !metadata.file_type().is_symlink() => {
            Ok(())
        }
        _ => Err(RealError::new(
            ErrorCode::ModelMissing,
            "load_model",
            false,
            format!("{label} weights are missing or are not a regular non-symlink file"),
        )),
    }
}

fn model_error(label: &str, error: Lux3dError) -> RealError {
    let missing = matches!(
        &error,
        Lux3dError::MissingWeightFile { .. } | Lux3dError::MissingCanonicalArtifact { .. }
    ) || matches!(&error, Lux3dError::ModelAssetIo { source, .. } if source.kind() == std::io::ErrorKind::NotFound);
    if missing {
        RealError::new(
            ErrorCode::ModelMissing,
            "load_model",
            false,
            format!("{label} weights are missing: {error}"),
        )
    } else {
        RealError::new(
            ErrorCode::InferenceFailed,
            "load_model",
            false,
            format!("{label} weights are corrupt or incompatible: {error}"),
        )
    }
}

fn inference_error(stage: &str, error: impl fmt::Display) -> RealError {
    let message = error.to_string();
    let lowercase = message.to_ascii_lowercase();
    let out_of_memory = lowercase.contains("out of memory")
        || lowercase.contains("outofmemory")
        || lowercase.contains("memory allocation failed");
    let code = if out_of_memory {
        ErrorCode::OutOfMemory
    } else if stage == "preprocess" && lowercase.contains("invalid input") {
        ErrorCode::InvalidImage
    } else {
        ErrorCode::InferenceFailed
    };
    RealError::new(code, stage, out_of_memory, message)
}

pub fn run_stdio() -> i32 {
    let Some(receiver) = spawn_request_reader() else {
        return EXIT_OPERATION_FAILURE;
    };
    let backend = Lux3dBackend::new();
    let device_name = backend
        .as_ref()
        .map(Lux3dBackend::device_name)
        .unwrap_or_else(|_| "unavailable".into());
    let mut emitter = Emitter::new();
    if emitter.ready(BACKEND).is_err() {
        return EXIT_OPERATION_FAILURE;
    }

    loop {
        match receiver.recv() {
            Ok(Incoming::Request(Request::Capabilities(_))) => {
                if emitter
                    .capabilities(BACKEND, &device_name, build_features())
                    .is_err()
                {
                    return EXIT_OPERATION_FAILURE;
                }
            }
            Ok(Incoming::Request(Request::Run(run))) => {
                return match &backend {
                    Ok(backend) => execute(backend, run, &receiver, &mut emitter, &device_name),
                    Err(error) => {
                        let _ = emitter.error(
                            &run.job_id,
                            1,
                            error.code,
                            &error.stage,
                            error.retryable,
                            &error.message,
                        );
                        EXIT_OPERATION_FAILURE
                    }
                };
            }
            Ok(Incoming::Request(Request::Cancel(_))) => {}
            Ok(Incoming::Invalid(error)) => {
                let _ = emitter.protocol_error(&error);
                return EXIT_PROTOCOL_FAILURE;
            }
            Ok(Incoming::Eof) | Err(_) => return EXIT_SUCCESS,
        }
    }
}

struct Job<'a> {
    backend: &'a Lux3dBackend,
    device_name: &'a str,
    receiver: &'a Receiver<Incoming>,
    emitter: &'a mut Emitter,
    job_id: String,
    seq: u64,
}

impl Job<'_> {
    fn stage(&mut self, stage: &str) -> Result<(), RealError> {
        self.emitter
            .progress(&self.job_id, self.seq, stage)
            .map_err(|error| RealError::internal("protocol", error.to_string()))?;
        self.seq += 1;
        self.checkpoint(stage)
    }

    fn checkpoint(&mut self, stage: &str) -> Result<(), RealError> {
        match checkpoint(
            self.receiver,
            self.emitter,
            &self.job_id,
            BACKEND,
            self.device_name,
            &build_features(),
        ) {
            Control::Continue => Ok(()),
            Control::Cancelled => Err(RealError::new(
                ErrorCode::Cancelled,
                stage,
                false,
                "generation cancelled",
            )),
            Control::Protocol(error) => {
                Err(RealError::new(error.code, "protocol", false, error.message))
            }
            Control::Io => Err(RealError::internal("protocol", "stdout write failed")),
        }
    }

    fn execute(&mut self, run: &RunRequest) -> Result<lumislice_gen_protocol::Artifact, RealError> {
        match run.op {
            Operation::Segment => {
                self.stage("decode")?;
                let source = load_image(Path::new(&run.input.image))?;
                let outcome = self.backend.segment_with_stage(
                    &source,
                    Path::new(run.models.birefnet.as_deref().unwrap_or("")),
                    |stage| self.stage(stage),
                )?;
                self.checkpoint("segment")?;
                self.stage("export")?;
                let image = outcome.into_image();
                publish_artifact(
                    run.output_partial(),
                    ArtifactKind::Png,
                    ArtifactLimits::default(),
                    |file| {
                        DynamicImage::ImageRgba8(image)
                            .write_to(file, ImageFormat::Png)
                            .map_err(|error| error.to_string())
                    },
                )
                .map_err(artifact_error)
            }
            Operation::Reconstruct => {
                let mesh = self.backend.reconstruct(
                    Path::new(&run.input.image),
                    Path::new(run.models.triposg.as_deref().unwrap_or("")),
                    &run.params,
                    |stage| self.stage(stage),
                )?;
                self.checkpoint("extract_mesh")?;
                self.stage("export")?;
                publish_artifact(
                    run.output_partial(),
                    ArtifactKind::Stl,
                    ArtifactLimits::default(),
                    |file| {
                        self.backend
                            .write_stl(&mesh, file)
                            .map_err(|error| error.to_string())
                    },
                )
                .map_err(artifact_error)
            }
        }
    }

    fn finish(&mut self, result: Result<lumislice_gen_protocol::Artifact, RealError>) -> i32 {
        match result {
            Ok(artifact) => match self.emitter.emit(&Event::Done(DoneEvent {
                protocol: lumislice_gen_protocol::PROTOCOL_VERSION,
                job_id: self.job_id.clone(),
                seq: self.seq,
                artifacts: vec![artifact],
            })) {
                Ok(()) => EXIT_SUCCESS,
                Err(_) => EXIT_OPERATION_FAILURE,
            },
            Err(error) => {
                let _ = self.emitter.error(
                    &self.job_id,
                    self.seq,
                    error.code,
                    &error.stage,
                    error.retryable,
                    &error.message,
                );
                if error.code == ErrorCode::Cancelled {
                    EXIT_CANCELLED
                } else if error.stage == "protocol" && error.code != ErrorCode::Internal {
                    EXIT_PROTOCOL_FAILURE
                } else {
                    EXIT_OPERATION_FAILURE
                }
            }
        }
    }
}

fn execute(
    backend: &Lux3dBackend,
    run: RunRequest,
    receiver: &Receiver<Incoming>,
    emitter: &mut Emitter,
    device_name: &str,
) -> i32 {
    let mut job = Job {
        backend,
        device_name,
        receiver,
        emitter,
        job_id: run.job_id.clone(),
        seq: 1,
    };
    let result = job.execute(&run);
    job.finish(result)
}

fn artifact_error(error: ProtocolError) -> RealError {
    RealError::new(error.code, "export", false, error.message)
}

fn write_binary_stl(
    output: &mut fs::File,
    vertices: &[Vec<f32>],
    faces: &[Vec<i64>],
) -> Result<(), String> {
    if faces.is_empty() || faces.len() > ArtifactLimits::default().max_triangles {
        return Err("mesh triangle count is outside its limit".into());
    }
    output
        .write_all(b"Lumislice TripoSG STL".as_slice())
        .and_then(|()| output.write_all(&[0_u8; 59]))
        .and_then(|()| output.write_all(&(faces.len() as u32).to_le_bytes()))
        .map_err(|error| error.to_string())?;
    for (triangle_index, face) in faces.iter().enumerate() {
        if face.len() != 3 {
            return Err(format!("mesh face {triangle_index} is not a triangle"));
        }
        let mut triangle = [[0.0_f32; 3]; 3];
        for (corner, &index) in face.iter().enumerate() {
            let index = usize::try_from(index)
                .ok()
                .and_then(|index| vertices.get(index))
                .ok_or_else(|| format!("mesh face {triangle_index} has an invalid vertex index"))?;
            if index.len() != 3 || index.iter().any(|value| !value.is_finite()) {
                return Err(format!("mesh face {triangle_index} has an invalid vertex"));
            }
            triangle[corner].copy_from_slice(index);
        }
        let normal = normal(triangle);
        for value in normal.into_iter().chain(triangle.into_iter().flatten()) {
            output
                .write_all(&value.to_le_bytes())
                .map_err(|error| error.to_string())?;
        }
        output
            .write_all(&0_u16.to_le_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn normal(vertices: [[f32; 3]; 3]) -> [f32; 3] {
    let a = [
        vertices[1][0] - vertices[0][0],
        vertices[1][1] - vertices[0][1],
        vertices[1][2] - vertices[0][2],
    ];
    let b = [
        vertices[2][0] - vertices[0][0],
        vertices[2][1] - vertices[0][1],
        vertices[2][2] - vertices[0][2],
    ];
    let cross = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let length = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if length > 0.0 {
        [cross[0] / length, cross[1] / length, cross[2] / length]
    } else {
        [0.0, 0.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_protocol_run_option_explicitly() {
        let params = Params {
            seed: 42,
            steps: 2,
            guidance_scale: 7.0,
            num_tokens: 1024,
            dense_octree_depth: 5,
            hierarchical_octree_depth: 6,
            query_chunk_size: 16_384,
            target_faces: 300_000,
            ..Params::default()
        };
        let options = triposg_options(&params);
        assert_eq!(options.steps, 2);
        assert_eq!(options.guidance_scale, 7.0);
        assert_eq!(options.seed, 42);
        assert_eq!(options.num_tokens, 1024);
        assert_eq!(options.dense_octree_depth, 5);
        assert_eq!(options.hierarchical_octree_depth, 6);
        assert_eq!(options.flash_octree_depth, 6);
        assert_eq!(options.query_chunk_size, 16_384);
        assert_eq!(options.faces, Some(300_000));
        assert!(options.use_flash_decoder);
        options.validate().unwrap();
    }

    #[test]
    fn valid_alpha_skips_before_touching_missing_weights() {
        let backend = Lux3dBackend::new().unwrap();
        let source = DynamicImage::ImageRgba8(RgbaImage::from_fn(10, 10, |x, _| {
            image::Rgba([0, 0, 0, if x == 0 { 0 } else { 255 }])
        }));
        let outcome = backend
            .segment(
                &source,
                Path::new("/tmp/lumislice-definitely-missing-weights"),
            )
            .unwrap();
        assert!(outcome.used_existing_alpha());
    }

    #[test]
    fn opaque_rgba_reconstruct_requires_segmentation() {
        let backend = Lux3dBackend::new().unwrap();
        let path = std::env::temp_dir().join(format!(
            "lumislice-opaque-reconstruct-{}.png",
            std::process::id()
        ));
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255])))
            .save(&path)
            .unwrap();
        let error = backend
            .reconstruct(
                &path,
                Path::new("/tmp/lumislice-definitely-missing-triposg.gguf"),
                &Params::default(),
                |_| Ok(()),
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidImage);
        assert_eq!(error.stage, "decode");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn corrupt_weights_are_structured_load_errors() {
        let backend = Lux3dBackend::new().unwrap();
        let path = std::env::temp_dir().join(format!(
            "lumislice-corrupt-weights-{}.safetensors",
            std::process::id()
        ));
        fs::write(&path, b"not safetensors").unwrap();
        let source =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255])));
        let error = backend.segment(&source, &path).unwrap_err();
        assert_eq!(error.code, ErrorCode::InferenceFailed);
        assert_eq!(error.stage, "load_model");
        assert!(!error.retryable);
        fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore = "requires LUMISLICE_TRIPOSG_TEST_WEIGHTS and LUMISLICE_BIREFNET_TEST_WEIGHTS"]
    fn real_weight_cpu_smoke() {
        let triposg = std::env::var_os("LUMISLICE_TRIPOSG_TEST_WEIGHTS").unwrap();
        let birefnet = std::env::var_os("LUMISLICE_BIREFNET_TEST_WEIGHTS").unwrap();
        let directory =
            std::env::temp_dir().join(format!("lumislice-real-smoke-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let source_path = directory.join("source.png");
        let source = DynamicImage::ImageRgba8(RgbaImage::from_fn(32, 32, |x, y| {
            image::Rgba([
                200,
                100,
                50,
                if (8..24).contains(&x) && (8..24).contains(&y) {
                    255
                } else {
                    0
                },
            ])
        }));
        source.save(&source_path).unwrap();
        let backend = Lux3dBackend::new().unwrap();
        let segmented = backend
            .segment(&source, Path::new(&birefnet))
            .unwrap()
            .into_image();
        segmented.save(&source_path).unwrap();
        let mesh = backend
            .reconstruct(
                &source_path,
                Path::new(&triposg),
                &Params::default(),
                |_| Ok(()),
            )
            .unwrap();
        let artifact = publish_artifact(
            directory.join("mesh.stl.partial").to_str().unwrap(),
            ArtifactKind::Stl,
            ArtifactLimits::default(),
            |file| {
                backend
                    .write_stl(&mesh, file)
                    .map_err(|error| error.to_string())
            },
        )
        .unwrap();
        assert!(artifact.bytes > 84);
        fs::remove_dir_all(directory).unwrap();
    }
}
