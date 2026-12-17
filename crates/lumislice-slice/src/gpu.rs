use crate::Seg;
use bytemuck::{Pod, Zeroable};
use lumislice_core::LayerImage;
use std::sync::mpsc;
use wgpu::util::DeviceExt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
}

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("no wgpu adapter is available: {0}")]
    NoAdapter(String),
    #[error("no hardware GPU found (only software renderer {0}); install the vendor GPU driver (NVIDIA cards must be in WDDM mode, not TCC) or use --slicer cpu")]
    SoftwareAdapter(String),
    #[error("could not create a wgpu device: {0}")]
    Device(String),
    #[error("GPU slicing input is too large for this adapter: {0}")]
    TooLarge(String),
    #[error("GPU buffer readback failed: {0}")]
    Readback(String),
}

pub struct GpuSlicer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bind_group_layout: wgpu::BindGroupLayout,
    mark_pipeline: wgpu::ComputePipeline,
    resolve_pipeline: wgpu::ComputePipeline,
    info: GpuAdapterInfo,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuSegment {
    a: [f32; 2],
    b: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    origin: [f32; 2],
    scale: [f32; 2],
    width: u32,
    height: u32,
    segment_count: u32,
    padding: u32,
}

pub fn probe() -> Result<GpuAdapterInfo, GpuError> {
    GpuSlicer::new().map(|slicer| slicer.info.clone())
}

impl GpuSlicer {
    pub fn new() -> Result<Self, GpuError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let requested =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            }))
            .map_err(|error| GpuError::NoAdapter(error.to_string()))?;
        let adapter = if is_software_adapter(&requested.get_info()) {
            let software_name = requested.get_info().name;
            pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
                .into_iter()
                .find(|candidate| !is_software_adapter(&candidate.get_info()))
                .ok_or(GpuError::SoftwareAdapter(software_name))?
        } else {
            requested
        };
        let adapter_info = adapter.get_info();
        let info = GpuAdapterInfo {
            name: adapter_info.name,
            backend: format!("{:?}", adapter_info.backend),
            device_type: format!("{:?}", adapter_info.device_type),
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Lumislice GPU slicer"),
            ..wgpu::DeviceDescriptor::default()
        }))
        .map_err(|error| GpuError::Device(error.to_string()))?;
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Lumislice GPU slicer bindings"),
            entries: &[
                binding(0, wgpu::BufferBindingType::Uniform),
                binding(1, wgpu::BufferBindingType::Storage { read_only: true }),
                binding(2, wgpu::BufferBindingType::Storage { read_only: false }),
                binding(3, wgpu::BufferBindingType::Storage { read_only: false }),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Lumislice GPU slicer pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Lumislice parity rasterizer"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu.wgsl").into()),
        });
        let pipeline = |label, entry_point| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some(entry_point),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let mark_pipeline = pipeline("Lumislice crossing pass", "mark_crossings");
        let resolve_pipeline = pipeline("Lumislice scanline resolve pass", "resolve_rows");
        Ok(Self {
            device,
            queue,
            bind_group_layout,
            mark_pipeline,
            resolve_pipeline,
            info,
        })
    }

    pub fn adapter_info(&self) -> &GpuAdapterInfo {
        &self.info
    }

    pub fn rasterize(
        &self,
        segments: &[Seg],
        width: u32,
        height: u32,
        origin_mm: [f32; 2],
        px_per_mm: [f32; 2],
    ) -> Result<LayerImage, GpuError> {
        let mut image = LayerImage::new(width, height);
        if segments.is_empty()
            || width == 0
            || height == 0
            || !origin_mm.iter().all(|value| value.is_finite())
            || !px_per_mm
                .iter()
                .all(|value| value.is_finite() && *value > 0.0)
        {
            return Ok(image);
        }
        let segments: Vec<_> = segments
            .iter()
            .filter(|segment| {
                segment
                    .a
                    .iter()
                    .chain(segment.b.iter())
                    .all(|value| value.is_finite())
            })
            .map(|segment| GpuSegment {
                a: segment.a,
                b: segment.b,
            })
            .collect();
        if segments.is_empty() {
            return Ok(image);
        }
        let pixel_count = u64::from(width)
            .checked_mul(u64::from(height))
            .ok_or_else(|| GpuError::TooLarge("pixel count overflow".into()))?;
        let crossing_count = u64::from(width)
            .checked_add(1)
            .and_then(|stride| stride.checked_mul(u64::from(height)))
            .ok_or_else(|| GpuError::TooLarge("crossing count overflow".into()))?;
        let output_bytes = pixel_count
            .checked_mul(4)
            .ok_or_else(|| GpuError::TooLarge("output size overflow".into()))?;
        let crossing_bytes = crossing_count
            .checked_mul(4)
            .ok_or_else(|| GpuError::TooLarge("crossing buffer size overflow".into()))?;
        let segment_bytes = (segments.len() as u64)
            .checked_mul(size_of::<GpuSegment>() as u64)
            .ok_or_else(|| GpuError::TooLarge("segment buffer size overflow".into()))?;
        let limits = self.device.limits();
        let storage_limit = limits.max_storage_buffer_binding_size;
        if output_bytes > storage_limit
            || crossing_bytes > storage_limit
            || segment_bytes > storage_limit
            || output_bytes > limits.max_buffer_size
            || crossing_bytes > limits.max_buffer_size
            || segment_bytes > limits.max_buffer_size
        {
            return Err(GpuError::TooLarge(format!(
                "{}×{} pixels and {} segments exceed buffer limits",
                width,
                height,
                segments.len()
            )));
        }
        let segment_groups = (segments.len() as u32).div_ceil(64);
        let row_groups = height.div_ceil(64);
        if segment_groups > limits.max_compute_workgroups_per_dimension
            || row_groups > limits.max_compute_workgroups_per_dimension
        {
            return Err(GpuError::TooLarge(
                "segment or row dispatch exceeds adapter limits".into(),
            ));
        }

        let params = Params {
            origin: origin_mm,
            scale: px_per_mm,
            width,
            height,
            segment_count: segments.len() as u32,
            padding: 0,
        };
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Lumislice raster parameters"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let segment_buffer = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Lumislice layer segments"),
                contents: bytemuck::cast_slice(&segments),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let crossings = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumislice parity crossings"),
            size: crossing_bytes,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: true,
        });
        let mut mapped = crossings
            .slice(..)
            .get_mapped_range_mut()
            .map_err(|error| GpuError::Readback(error.to_string()))?;
        mapped.slice(..).fill(0);
        drop(mapped);
        crossings.unmap();
        let output = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumislice layer pixels"),
            size: output_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumislice layer readback"),
            size: output_bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Lumislice raster resources"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: segment_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: crossings.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Lumislice GPU raster commands"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Lumislice GPU raster passes"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &bind_group, &[]);
            pass.set_pipeline(&self.mark_pipeline);
            pass.dispatch_workgroups(segment_groups, 1, 1);
            pass.set_pipeline(&self.resolve_pipeline);
            pass.dispatch_workgroups(row_groups, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &readback, 0, output_bytes);
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| GpuError::Readback(error.to_string()))?;
        receiver
            .recv()
            .map_err(|error| GpuError::Readback(error.to_string()))?
            .map_err(|error| GpuError::Readback(error.to_string()))?;
        let mapped = readback
            .get_mapped_range(..)
            .map_err(|error| GpuError::Readback(error.to_string()))?;
        let words: &[u32] = bytemuck::cast_slice(&mapped);
        image.pixels = words
            .iter()
            .map(|value| *value as u8)
            .collect::<Vec<_>>()
            .into();
        drop(mapped);
        readback.unmap();
        Ok(image)
    }
}

fn is_software_adapter(info: &wgpu::AdapterInfo) -> bool {
    is_software_adapter_name(&info.name, info.device_type)
}

fn is_software_adapter_name(name: &str, device_type: wgpu::DeviceType) -> bool {
    const SOFTWARE_NAMES: &[&str] = &[
        "microsoft basic render driver",
        "llvmpipe",
        "swiftshader",
        "warp",
        "softpipe",
        "lavapipe",
    ];
    device_type == wgpu::DeviceType::Cpu
        || SOFTWARE_NAMES
            .iter()
            .any(|marker| name.to_lowercase().contains(marker))
}

fn binding(binding: u32, ty: wgpu::BufferBindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_adapter_classifier_rejects_cpu_and_known_renderers() {
        assert!(is_software_adapter_name(
            "NVIDIA GeForce RTX 3080",
            wgpu::DeviceType::Cpu
        ));
        for name in [
            "Microsoft Basic Render Driver",
            "llvmpipe (LLVM 15.0.7, 256 bits)",
            "Google SwiftShader",
            "Microsoft WARP",
            "softpipe",
            "lavapipe",
            "MICROSOFT BASIC RENDER DRIVER",
            "LLVMPIPE",
            "SWIFTSHADER",
            "warp",
            "SOFTPIPE",
            "LAVAPIPE",
        ] {
            assert!(
                is_software_adapter_name(name, wgpu::DeviceType::Other),
                "accepted software renderer {name}"
            );
        }
    }

    #[test]
    fn software_adapter_classifier_accepts_hardware() {
        for (name, device_type) in [
            ("NVIDIA GeForce RTX 3080", wgpu::DeviceType::DiscreteGpu),
            ("AMD Radeon Graphics", wgpu::DeviceType::IntegratedGpu),
            ("Intel Arc", wgpu::DeviceType::VirtualGpu),
            ("Custom accelerator", wgpu::DeviceType::Other),
        ] {
            assert!(!is_software_adapter_name(name, device_type));
        }
    }

    #[test]
    fn software_adapter_error_explains_driver_and_cpu_options() {
        let message = GpuError::SoftwareAdapter("Microsoft Basic Render Driver".into()).to_string();
        assert!(message.contains("no hardware GPU found"));
        assert!(message.contains("Microsoft Basic Render Driver"));
        assert!(message.contains("WDDM"));
        assert!(message.contains("--slicer cpu"));
    }

    fn slicer() -> Option<GpuSlicer> {
        match GpuSlicer::new() {
            Ok(slicer) => {
                eprintln!("GPU parity adapter: {:?}", slicer.adapter_info());
                Some(slicer)
            }
            Err(error) => {
                eprintln!("SKIP GPU parity tests: {error}");
                None
            }
        }
    }

    fn polygons() -> Vec<Seg> {
        let mut segments = Vec::new();
        for (cx, cy, rx, ry, count) in [
            (9.37, 8.21, 6.4, 5.7, 17),
            (19.1, 12.3, 4.2, 7.1, 13),
            (9.37, 8.21, 2.8, 2.1, 11),
        ] {
            let points: Vec<_> = (0..count)
                .map(|index| {
                    let angle = index as f32 * std::f32::consts::TAU / count as f32;
                    [cx + rx * angle.cos(), cy + ry * angle.sin()]
                })
                .collect();
            for index in 0..points.len() {
                segments.push(Seg {
                    a: points[index],
                    b: points[(index + 1) % points.len()],
                });
            }
        }
        segments
    }

    #[test]
    fn binary_layers_match_cpu_exactly() {
        let Some(slicer) = slicer() else {
            return;
        };
        let segments = polygons();
        for (origin, scale) in [([0.0, 0.0], [3.1, 2.7]), ([-0.17, 0.09], [2.9, 3.3])] {
            let expected = crate::rasterize(&segments, 96, 72, origin, scale);
            let actual = slicer.rasterize(&segments, 96, 72, origin, scale).unwrap();
            assert_eq!(actual.pixels, expected.pixels);
        }
    }

    #[test]
    fn antialiased_layers_match_cpu_within_one_gray_level() {
        let Some(slicer) = slicer() else {
            return;
        };
        let segments = polygons();
        let level = 4;
        let width = 96;
        let height = 72;
        let scale = [3.1, 2.7];
        let mut cpu = vec![0_u32; (width * height) as usize];
        let mut gpu = vec![0_u32; (width * height) as usize];
        for y_sample in 0..level {
            for x_sample in 0..level {
                let offset = |sample: u32| (sample as f32 + 0.5) / level as f32 - 0.5;
                let origin = [offset(x_sample) / scale[0], offset(y_sample) / scale[1]];
                let expected = crate::rasterize(&segments, width, height, origin, scale);
                let actual = slicer
                    .rasterize(&segments, width, height, origin, scale)
                    .unwrap();
                for ((cpu, gpu), (expected, actual)) in cpu.iter_mut().zip(gpu.iter_mut()).zip(
                    expected
                        .pixels
                        .as_raw()
                        .unwrap()
                        .iter()
                        .zip(actual.pixels.as_raw().unwrap()),
                ) {
                    *cpu += u32::from(*expected);
                    *gpu += u32::from(*actual);
                }
            }
        }
        let samples = level * level;
        let maximum_difference = cpu
            .into_iter()
            .zip(gpu)
            .map(|(cpu, gpu)| {
                let cpu = ((cpu + samples / 2) / samples) as i32;
                let gpu = ((gpu + samples / 2) / samples) as i32;
                (cpu - gpu).unsigned_abs()
            })
            .max()
            .unwrap_or(0);
        assert!(
            maximum_difference <= 1,
            "maximum AA difference: {maximum_difference}"
        );
    }
}
