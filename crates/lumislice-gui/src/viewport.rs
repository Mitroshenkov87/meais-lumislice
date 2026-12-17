use crate::analysis::{FaceHighlight, HighlightMap, ThicknessHeatMap};
use crate::collision::CollisionHighlightMap;
use crate::measurement::{Measurement, MeasurementValue, SurfaceSample};
use crate::scene::{ModelId, Scene, SceneModel, SceneSupport, SupportId, SupportOrigin, Transform};
use crate::theme;
use eframe::egui::{self, PaintCallbackInfo};
use eframe::egui_wgpu::{self, wgpu};
use lumislice_core::MachineProfile;
use lumislice_supports::{SupportProfile, SupportSegment, SupportStructure};
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::Arc;
use wgpu::util::DeviceExt as _;

#[derive(Clone, Copy, Debug)]
pub struct Orbit {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub pan: [f32; 3],
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            yaw: -2.35,
            pitch: 0.65,
            zoom: 1.0,
            pan: [0.0; 3],
        }
    }
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
#[serde(default)]
pub struct ViewSettings {
    pub background_color: [u8; 3],
    pub platform_color: [u8; 3],
    pub grid_color: [u8; 3],
    pub model_color: [u8; 3],
    pub show_grid: bool,
    pub grid_spacing_mm: f32,
    pub light_direction: [f32; 3],
    pub light_intensity: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            background_color: [0x0B, 0x0B, 0x0D],
            platform_color: [0x0E, 0x0E, 0x10],
            grid_color: [0x26, 0x26, 0x2A],
            model_color: [0x80, 0x87, 0x94],
            show_grid: true,
            grid_spacing_mm: 10.0,
            light_direction: [0.35, 0.55, 0.9],
            light_intensity: 1.0,
        }
    }
}

impl ViewSettings {
    pub fn sanitized(mut self) -> Self {
        if !self.grid_spacing_mm.is_finite() {
            self.grid_spacing_mm = 10.0;
        }
        self.grid_spacing_mm = self.grid_spacing_mm.clamp(0.5, 100.0);
        if !self.light_intensity.is_finite() {
            self.light_intensity = 1.0;
        }
        self.light_intensity = self.light_intensity.clamp(0.05, 2.0);
        if !self.light_direction.iter().all(|value| value.is_finite())
            || dot(self.light_direction, self.light_direction) <= 1.0e-12
        {
            self.light_direction = Self::default().light_direction;
        }
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionAxis {
    #[default]
    X,
    Y,
    Z,
}

#[derive(Clone, Debug)]
pub struct ClippingPlane {
    pub enabled: bool,
    pub axis: SectionAxis,
    pub position_mm: f32,
    pub flipped: bool,
    pub capped: bool,
    cache_signature: Option<[u32; 4]>,
    cache_keys: HashMap<ModelId, (usize, [u32; 9])>,
    caps: HashMap<ModelId, Vec<[[f32; 3]; 3]>>,
}

impl Default for ClippingPlane {
    fn default() -> Self {
        Self {
            enabled: false,
            axis: SectionAxis::Z,
            position_mm: 0.0,
            flipped: false,
            capped: true,
            cache_signature: None,
            cache_keys: HashMap::new(),
            caps: HashMap::new(),
        }
    }
}

impl ClippingPlane {
    pub fn normal_offset(&self) -> ([f32; 3], f32) {
        let axis = match self.axis {
            SectionAxis::X => 0,
            SectionAxis::Y => 1,
            SectionAxis::Z => 2,
        };
        let mut normal = [0.0; 3];
        normal[axis] = if self.flipped { -1.0 } else { 1.0 };
        (normal, normal[axis] * self.position_mm)
    }

    pub fn signature(&self) -> [u32; 4] {
        let (normal, offset) = self.normal_offset();
        [
            normal[0].to_bits(),
            normal[1].to_bits(),
            normal[2].to_bits(),
            offset.to_bits(),
        ]
    }

    pub fn caps(&self) -> &HashMap<ModelId, Vec<[[f32; 3]; 3]>> {
        &self.caps
    }

    pub fn clear_caps(&mut self) {
        self.caps.clear();
        self.cache_keys.clear();
    }

    pub fn install_caps(
        &mut self,
        signature: [u32; 4],
        caps: HashMap<ModelId, Vec<[[f32; 3]; 3]>>,
    ) {
        if self.signature() == signature {
            self.caps = caps;
        }
    }

    pub fn uniform(&self) -> [f32; 8] {
        let (normal, offset) = self.normal_offset();
        [
            normal[0],
            normal[1],
            normal[2],
            offset,
            if self.enabled { 1.0 } else { 0.0 },
            0.0,
            0.0,
            0.0,
        ]
    }

    fn geometry_plane(&self) -> lumislice_mesh_ops::Plane {
        let (normal, _) = self.normal_offset();
        let mut point = [0.0; 3];
        point[match self.axis {
            SectionAxis::X => 0,
            SectionAxis::Y => 1,
            SectionAxis::Z => 2,
        }] = self.position_mm;
        lumislice_mesh_ops::Plane::new(point, normal)
    }

    pub fn caps_for_models(
        &mut self,
        models: &[SceneModel],
    ) -> &HashMap<ModelId, Vec<[[f32; 3]; 3]>> {
        let (normal, offset) = self.normal_offset();
        let signature = [
            normal[0].to_bits(),
            normal[1].to_bits(),
            normal[2].to_bits(),
            offset.to_bits(),
        ];
        if self.cache_signature != Some(signature) {
            self.caps.clear();
            self.cache_keys.clear();
            self.cache_signature = Some(signature);
        }
        if !self.enabled || !self.capped {
            self.caps.clear();
            self.cache_keys.clear();
            return &self.caps;
        }
        let visible: HashMap<_, _> = models
            .iter()
            .filter(|model| !model.hidden)
            .map(|model| (model.id, model))
            .collect();
        self.caps.retain(|id, _| visible.contains_key(id));
        self.cache_keys.retain(|id, _| visible.contains_key(id));
        for (id, model) in visible {
            let transform = model.transform;
            let transform_key = [
                transform.position[0].to_bits(),
                transform.position[1].to_bits(),
                transform.position[2].to_bits(),
                transform.rotation_deg[0].to_bits(),
                transform.rotation_deg[1].to_bits(),
                transform.rotation_deg[2].to_bits(),
                transform.scale_percent[0].to_bits(),
                transform.scale_percent[1].to_bits(),
                transform.scale_percent[2].to_bits(),
            ];
            let mesh_key = Arc::as_ptr(&model.mesh) as usize;
            if self
                .cache_keys
                .get(&id)
                .is_some_and(|(mesh, transform)| *mesh == mesh_key && *transform == transform_key)
            {
                continue;
            }
            let world_mesh = model.world_mesh();
            let caps = lumislice_mesh_ops::cut(&world_mesh, self.geometry_plane())
                .map(|cut| {
                    cut.tris
                        .into_iter()
                        .filter(|triangle| {
                            triangle
                                .iter()
                                .all(|point| (dot(*point, normal) - offset).abs() <= 0.001)
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.cache_keys.insert(id, (mesh_key, transform_key));
            self.caps.insert(id, caps);
        }
        &self.caps
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ViewportOptions<'a> {
    pub collision_highlights: &'a Arc<CollisionHighlightMap>,
    pub measurement: &'a Measurement,
    pub settings: &'a ViewSettings,
    pub select_base_face: bool,
    pub thickness_heatmap: &'a Option<Arc<ThicknessHeatMap>>,
    pub selected_drain: Option<DrainSelection>,
    pub paint_support_regions: bool,
    pub clipping: &'a ClippingPlane,
    pub section_caps: &'a HashMap<ModelId, Vec<[[f32; 3]; 3]>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GizmoMode {
    #[default]
    Move,
    Rotate,
    Scale,
}

#[derive(Clone, Copy, Debug)]
pub struct TransformEdit {
    pub id: ModelId,
    pub transform: Transform,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SupportAuthoringMode {
    #[default]
    Single,
    Freehand,
    Contour,
    TwoPoint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SupportSelection {
    pub model_id: ModelId,
    pub support_id: SupportId,
}

#[derive(Clone, Copy, Debug)]
pub struct SupportSurfaceEdit {
    pub selection: SupportSelection,
    pub position: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DrainSelection {
    pub model_id: ModelId,
    pub drain_index: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct DrainSurfaceEdit {
    pub selection: DrainSelection,
    pub position: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionPaintAction {
    Enforce,
    Block,
    Erase,
}

#[derive(Clone, Copy, Debug)]
pub struct RegionPaintEdit {
    pub hit: SurfaceHit,
    pub action: RegionPaintAction,
}

#[derive(Clone, Copy, Debug)]
pub struct ModelSelection {
    pub id: ModelId,
    pub ctrl: bool,
    pub shift: bool,
    pub keep_selection: bool,
}

#[derive(Clone, Debug)]
pub struct ViewportEvent {
    pub rect: egui::Rect,
    pub selected: Option<ModelSelection>,
    pub transform: Option<TransformEdit>,
    pub support_added: Option<SupportSurfaceEdit>,
    pub support_stroke: Vec<SupportSurfaceEdit>,
    pub support_marker_clicked: Option<SupportSelection>,
    pub support_removed: Option<SupportSelection>,
    pub support_moved: Option<SupportSurfaceEdit>,
    pub support_selected: Option<SupportSelection>,
    pub measurement_hit: Option<SurfaceSample>,
    pub base_face_hit: Option<SurfaceHit>,
    pub drain_selected: Option<DrainSelection>,
    pub drain_moved: Option<DrainSurfaceEdit>,
    pub drain_drag_finished: bool,
    pub region_stroke: Vec<RegionPaintEdit>,
}

impl Default for ViewportEvent {
    fn default() -> Self {
        Self {
            rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::ZERO),
            selected: None,
            transform: None,
            support_added: None,
            support_stroke: Vec::new(),
            support_marker_clicked: None,
            support_removed: None,
            support_moved: None,
            support_selected: None,
            measurement_hit: None,
            base_face_hit: None,
            drain_selected: None,
            drain_moved: None,
            drain_drag_finished: false,
            region_stroke: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum GizmoHit {
    Move(Option<usize>),
    Rotate(usize),
    Scale,
}

#[derive(Clone, Copy, Debug)]
enum GizmoDrag {
    Move {
        id: ModelId,
        original: Transform,
        start: [f32; 3],
        axis: Option<usize>,
    },
    Rotate {
        id: ModelId,
        original: Transform,
        axis: usize,
        center: [f32; 3],
        start_angle: f32,
    },
    Scale {
        id: ModelId,
        original: Transform,
        center: egui::Pos2,
        start_distance: f32,
    },
}

#[derive(Default)]
pub struct GizmoState {
    drag: Option<GizmoDrag>,
    support_drag: Option<SupportSelection>,
    drain_drag: Option<DrainSelection>,
    support_stroke: Vec<SupportSurfaceEdit>,
    region_stroke: Vec<RegionPaintEdit>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    color: [f32; 4],
}

struct ViewportResources {
    pipeline: wgpu::RenderPipeline,
    camera_bind_group: wgpu::BindGroup,
    camera_buffer: wgpu::Buffer,
    lighting_buffer: wgpu::Buffer,
    section_buffer: wgpu::Buffer,
}

struct FrameGeometry {
    vertex_buffer: wgpu::Buffer,
    vertex_count: u32,
}

pub fn initialize(cc: &eframe::CreationContext<'_>) {
    let Some(render_state) = cc.wgpu_render_state.as_ref() else {
        return;
    };
    let device = &render_state.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Lumislice viewport"),
        source: wgpu::ShaderSource::Wgsl(include_str!("viewport.wgsl").into()),
    });
    let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Lumislice camera layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(16),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: NonZeroU64::new(32),
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Lumislice viewport layout"),
        bind_group_layouts: &[Some(&camera_layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Lumislice viewport pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Vertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x3,
                    1 => Float32x3,
                    2 => Float32x4
                ],
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: render_state.target_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Lumislice camera"),
        contents: bytemuck::cast_slice(&[0.0_f32; 16]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let lighting_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Lumislice lighting"),
        contents: bytemuck::cast_slice(&[0.0_f32; 4]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let section_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Lumislice section plane"),
        contents: bytemuck::cast_slice(&[0.0_f32; 8]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Lumislice camera bind group"),
        layout: &camera_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: lighting_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: section_buffer.as_entire_binding(),
            },
        ],
    });
    render_state
        .renderer
        .write()
        .callback_resources
        .insert(ViewportResources {
            pipeline,
            camera_bind_group,
            camera_buffer,
            lighting_buffer,
            section_buffer,
        });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewGeometry {
    pub plate: [f32; 2],
    pub build_height_mm: f32,
    pub resolution: (u32, u32),
}

impl From<&MachineProfile> for ViewGeometry {
    fn from(profile: &MachineProfile) -> Self {
        Self {
            plate: [profile.display_mm.0, profile.display_mm.1],
            build_height_mm: profile.build_height_mm,
            resolution: profile.resolution,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    scene: &Scene,
    machine: &MachineProfile,
    out_of_bounds: &[ModelId],
    highlights: &Arc<HighlightMap>,
    orbit: &mut Orbit,
    mode: GizmoMode,
    state: &mut GizmoState,
    manual_supports: bool,
    authoring_mode: SupportAuthoringMode,
    selected_support: Option<SupportSelection>,
    options: ViewportOptions<'_>,
) -> ViewportEvent {
    let geometry = ViewGeometry::from(machine);
    let measuring = options.measurement.active();
    let surface_picking = measuring || options.select_base_face;
    let available = ui.available_size().max(egui::vec2(240.0, 240.0));
    let (rect, response) = ui.allocate_exact_size(available, egui::Sense::click_and_drag());
    let aspect = rect.width() / rect.height().max(1.0);
    let previous_camera = Camera::new(
        geometry.plate,
        geometry.build_height_mm,
        scene.models(),
        *orbit,
        aspect,
    );
    let drag = response.drag_motion();
    if response.dragged_by(egui::PointerButton::Secondary) && !options.paint_support_regions {
        orbit.yaw += drag.x * 0.008;
        orbit.pitch = (orbit.pitch - drag.y * 0.008).clamp(0.12, 1.45);
    }
    if response.dragged_by(egui::PointerButton::Middle) {
        let world_per_pixel = previous_camera.world_per_pixel(rect);
        orbit.pan = add(
            orbit.pan,
            add(
                scale(previous_camera.right, -drag.x * world_per_pixel),
                scale(previous_camera.up, drag.y * world_per_pixel),
            ),
        );
    }
    let camera = Camera::new(
        geometry.plate,
        geometry.build_height_mm,
        scene.models(),
        *orbit,
        aspect,
    );
    let modifiers = ui.input(|input| input.modifiers);
    let mut event = ViewportEvent {
        rect,
        ..ViewportEvent::default()
    };

    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        let pointer = ui.input(|input| input.pointer.latest_pos());
        let over_selected = pointer
            .and_then(|position| pick_model(scene.models(), &camera, rect, position))
            .is_some_and(|id| scene.is_selected(id));
        if !manual_supports
            && !surface_picking
            && modifiers.ctrl
            && over_selected
            && scroll.abs() > f32::EPSILON
        {
            if let Some(model) = scene.selected_model() {
                let mut transform = model.transform;
                transform.scale_percent =
                    uniform_scale(1.0, (scroll * 0.002).exp(), transform.scale_percent);
                event.transform = Some(TransformEdit {
                    id: model.id,
                    transform,
                });
            }
        } else {
            orbit.zoom = (orbit.zoom * (scroll * 0.001).exp()).clamp(0.35, 4.0);
        }
    }

    let camera = Camera::new(
        geometry.plate,
        geometry.build_height_mm,
        scene.models(),
        *orbit,
        aspect,
    );
    let pointer_over_selected = response
        .hover_pos()
        .and_then(|position| pick_model(scene.models(), &camera, rect, position))
        .is_some_and(|id| scene.is_selected(id));
    let show_gizmo = should_show_gizmo(
        manual_supports || options.paint_support_regions,
        surface_picking,
        pointer_over_selected,
        state.drag.is_some(),
    );
    let gizmo = show_gizmo
        .then(|| GizmoGeometry::new(scene, &camera, rect, mode, modifiers.shift))
        .flatten();
    let markers = manual_supports.then(|| support_markers(scene, &camera, rect));
    let drain_markers = drain_markers(scene, &camera, rect);
    if options.paint_support_regions {
        let primary = response.drag_started_by(egui::PointerButton::Primary);
        let secondary = response.drag_started_by(egui::PointerButton::Secondary);
        if primary || secondary {
            if let Some(position) = response.interact_pointer_pos() {
                let action = if modifiers.shift {
                    RegionPaintAction::Erase
                } else if secondary {
                    RegionPaintAction::Block
                } else {
                    RegionPaintAction::Enforce
                };
                state.region_stroke = pick_surface(scene.models(), &camera, rect, position)
                    .map(|hit| vec![RegionPaintEdit { hit, action }])
                    .unwrap_or_default();
            }
        }
        if (response.dragged_by(egui::PointerButton::Primary)
            || response.dragged_by(egui::PointerButton::Secondary))
            && !state.region_stroke.is_empty()
        {
            if let Some(position) = response.interact_pointer_pos() {
                let first = state.region_stroke[0];
                if let Some(hit) = pick_surface(scene.models(), &camera, rect, position)
                    .filter(|hit| hit.model_id == first.hit.model_id)
                {
                    state.region_stroke.push(RegionPaintEdit {
                        hit,
                        action: first.action,
                    });
                }
            }
        }
    } else if manual_supports {
        let hovered = response.hover_pos().and_then(|position| {
            markers
                .as_deref()
                .and_then(|markers| pick_support(markers, position))
        });
        event.support_selected = state.support_drag.or(hovered);
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(position) = response.interact_pointer_pos() {
                state.support_drag = markers
                    .as_deref()
                    .and_then(|markers| pick_support(markers, position));
                event.support_selected = state.support_drag;
                if state.support_drag.is_none()
                    && matches!(
                        authoring_mode,
                        SupportAuthoringMode::Freehand | SupportAuthoringMode::Contour
                    )
                {
                    state.support_stroke = pick_surface(scene.models(), &camera, rect, position)
                        .map(|hit| {
                            vec![SupportSurfaceEdit {
                                selection: SupportSelection {
                                    model_id: hit.model_id,
                                    support_id: 0,
                                },
                                position: hit.position,
                            }]
                        })
                        .unwrap_or_default();
                }
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(selection), Some(position)) =
                (state.support_drag, response.interact_pointer_pos())
            {
                if let Some(hit) = pick_surface(scene.models(), &camera, rect, position)
                    .filter(|hit| hit.model_id == selection.model_id)
                {
                    event.support_moved = Some(SupportSurfaceEdit {
                        selection,
                        position: hit.position,
                    });
                }
            } else if !state.support_stroke.is_empty() {
                if let Some(position) = response.interact_pointer_pos() {
                    let model_id = state.support_stroke[0].selection.model_id;
                    if let Some(hit) = pick_surface(scene.models(), &camera, rect, position)
                        .filter(|hit| hit.model_id == model_id)
                    {
                        state.support_stroke.push(SupportSurfaceEdit {
                            selection: SupportSelection {
                                model_id,
                                support_id: 0,
                            },
                            position: hit.position,
                        });
                    }
                }
            }
        }
        if response.clicked() {
            if let Some(position) = response.interact_pointer_pos() {
                if let Some(selection) = markers
                    .as_deref()
                    .and_then(|markers| pick_support(markers, position))
                {
                    if authoring_mode == SupportAuthoringMode::TwoPoint {
                        event.support_marker_clicked = Some(selection);
                    } else {
                        event.support_removed = Some(selection);
                    }
                } else if let Some(hit) = pick_surface(scene.models(), &camera, rect, position) {
                    event.support_added = Some(SupportSurfaceEdit {
                        selection: SupportSelection {
                            model_id: hit.model_id,
                            support_id: 0,
                        },
                        position: hit.position,
                    });
                }
            }
        }
    } else if surface_picking {
        if response.clicked() {
            let hit = response
                .interact_pointer_pos()
                .and_then(|position| pick_surface(scene.models(), &camera, rect, position));
            if options.select_base_face {
                event.base_face_hit = hit;
            } else {
                event.measurement_hit = hit.map(|hit| SurfaceSample {
                    position: hit.position,
                    normal: hit.normal,
                    model_id: Some(hit.model_id),
                });
            }
        }
    } else {
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(position) = response.interact_pointer_pos() {
                state.drain_drag = pick_drain(&drain_markers, position);
                if state.drain_drag.is_some() {
                    event.drain_selected = state.drain_drag;
                } else {
                    begin_gizmo_drag(
                        scene,
                        &camera,
                        rect,
                        mode,
                        modifiers.shift,
                        gizmo.as_ref(),
                        position,
                        state,
                        &mut event,
                    );
                }
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(selection), Some(position)) =
                (state.drain_drag, response.interact_pointer_pos())
            {
                if let Some(hit) = pick_surface(scene.models(), &camera, rect, position)
                    .filter(|hit| hit.model_id == selection.model_id)
                {
                    event.drain_moved = Some(DrainSurfaceEdit {
                        selection,
                        position: hit.position,
                    });
                }
            } else if let (Some(drag), Some(position)) =
                (state.drag, response.interact_pointer_pos())
            {
                event.transform = update_gizmo_drag(drag, &camera, rect, position);
            }
        }
        if response.clicked() {
            let position = response.interact_pointer_pos();
            event.drain_selected =
                position.and_then(|position| pick_drain(&drain_markers, position));
            if event.drain_selected.is_none() {
                event.selected = position
                    .and_then(|position| pick_model(scene.models(), &camera, rect, position))
                    .map(|id| ModelSelection {
                        id,
                        ctrl: modifiers.ctrl,
                        shift: modifiers.shift,
                        keep_selection: false,
                    });
            }
        }
    }
    if response.drag_stopped_by(egui::PointerButton::Primary)
        || response.drag_stopped_by(egui::PointerButton::Secondary)
    {
        state.drag = None;
        state.support_drag = None;
        event.drain_drag_finished = state.drain_drag.take().is_some();
        if !state.support_stroke.is_empty() {
            event.support_stroke = std::mem::take(&mut state.support_stroke);
        }
        if !state.region_stroke.is_empty() {
            event.region_stroke = std::mem::take(&mut state.region_stroke);
        }
    }

    ui.painter()
        .rect_filled(rect, 10.0, color32(options.settings.background_color));
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(
        rect,
        ViewportCallback {
            models: scene.models().to_vec(),
            selected: scene.selected_ids().iter().copied().collect(),
            active: scene.selected(),
            selected_support,
            plate: geometry.plate,
            build_height_mm: geometry.build_height_mm,
            out_of_bounds: out_of_bounds.to_vec(),
            highlights: Arc::clone(highlights),
            collision_highlights: Arc::clone(options.collision_highlights),
            thickness_heatmap: options.thickness_heatmap.clone(),
            settings: options.settings.clone(),
            orbit: *orbit,
            aspect,
            // Support columns are shown whenever they exist; the editable markers
            // stay exclusive to the manual-supports mode.
            show_supports: manual_supports || scene.models().iter().any(|m| !m.supports.is_empty()),
            support_profile: scene.support_profile(),
            section: options.clipping.uniform(),
            section_caps: options.section_caps.clone(),
        },
    ));
    if let Some(gizmo) = gizmo {
        paint_gizmo(ui.painter(), &gizmo, mode, modifiers.shift);
    }
    if let Some(markers) = markers {
        paint_support_markers(
            ui.painter(),
            &markers,
            event.support_selected.or(selected_support),
        );
    }
    paint_drain_markers(ui.painter(), &drain_markers, options.selected_drain);
    paint_measurement(ui.painter(), &camera, rect, options.measurement);
    event
}

struct ViewportCallback {
    models: Vec<SceneModel>,
    selected: Vec<ModelId>,
    active: Option<ModelId>,
    selected_support: Option<SupportSelection>,
    plate: [f32; 2],
    build_height_mm: f32,
    out_of_bounds: Vec<ModelId>,
    highlights: Arc<HighlightMap>,
    collision_highlights: Arc<CollisionHighlightMap>,
    thickness_heatmap: Option<Arc<ThicknessHeatMap>>,
    settings: ViewSettings,
    orbit: Orbit,
    aspect: f32,
    show_supports: bool,
    support_profile: SupportProfile,
    section: [f32; 8],
    section_caps: HashMap<ModelId, Vec<[[f32; 3]; 3]>>,
}

impl egui_wgpu::CallbackTrait for ViewportCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let camera = Camera::new(
            self.plate,
            self.build_height_mm,
            &self.models,
            self.orbit,
            self.aspect,
        );
        if let Some(viewport) = resources.get::<ViewportResources>() {
            queue.write_buffer(
                &viewport.camera_buffer,
                0,
                bytemuck::cast_slice(&camera.view_projection),
            );
            queue.write_buffer(
                &viewport.lighting_buffer,
                0,
                bytemuck::cast_slice(&lighting_uniform(&self.settings)),
            );
            queue.write_buffer(
                &viewport.section_buffer,
                0,
                bytemuck::cast_slice(&self.section),
            );
        }
        let vertices = build_vertices(
            self.plate,
            self.build_height_mm,
            &self.models,
            &self.selected,
            self.active,
            &self.out_of_bounds,
            &self.highlights,
            &self.collision_highlights,
            self.thickness_heatmap.as_deref(),
            &self.settings,
            &camera,
            self.show_supports,
            self.selected_support,
            self.support_profile,
            self.section,
            &self.section_caps,
        );
        if !vertices.is_empty() {
            let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Lumislice frame geometry"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            resources.insert(FrameGeometry {
                vertex_buffer,
                vertex_count: vertices.len() as u32,
            });
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let (Some(viewport), Some(frame)) = (
            resources.get::<ViewportResources>(),
            resources.get::<FrameGeometry>(),
        ) else {
            return;
        };
        render_pass.set_pipeline(&viewport.pipeline);
        render_pass.set_bind_group(0, &viewport.camera_bind_group, &[]);
        render_pass.set_vertex_buffer(0, frame.vertex_buffer.slice(..));
        render_pass.draw(0..frame.vertex_count, 0..1);
    }
}

#[derive(Clone, Copy)]
struct Camera {
    eye: [f32; 3],
    forward: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    distance: f32,
    fov_y: f32,
    view_projection: [f32; 16],
}

impl Camera {
    fn new(
        plate: [f32; 2],
        build_height_mm: f32,
        _models: &[SceneModel],
        orbit: Orbit,
        aspect: f32,
    ) -> Self {
        let scene_size = plate[0].max(plate[1]).max(build_height_mm);
        let target = add(
            [plate[0] * 0.5, plate[1] * 0.5, build_height_mm * 0.35],
            orbit.pan,
        );
        let distance = scene_size * 2.1 / orbit.zoom;
        let eye = add(
            target,
            [
                distance * orbit.pitch.cos() * orbit.yaw.cos(),
                distance * orbit.pitch.cos() * orbit.yaw.sin(),
                distance * orbit.pitch.sin(),
            ],
        );
        let forward = normalize(sub(target, eye));
        let right = normalize(cross(forward, [0.0, 0.0, 1.0]));
        let up = cross(right, forward);
        let fov_y = 45.0_f32.to_radians();
        let view = look_at(eye, target, [0.0, 0.0, 1.0]);
        let projection = perspective(fov_y, aspect, distance * 0.001, distance * 8.0);
        Self {
            eye,
            forward,
            right,
            up,
            distance,
            fov_y,
            view_projection: multiply(projection, view),
        }
    }

    fn depth(&self, point: [f32; 3]) -> f32 {
        dot(sub(point, self.eye), self.forward)
    }

    fn world_per_pixel(&self, rect: egui::Rect) -> f32 {
        2.0 * self.distance * (self.fov_y * 0.5).tan() / rect.height().max(1.0)
    }

    fn project(&self, rect: egui::Rect, point: [f32; 3]) -> Option<egui::Pos2> {
        let matrix = self.view_projection;
        let clip = [
            matrix[0] * point[0] + matrix[4] * point[1] + matrix[8] * point[2] + matrix[12],
            matrix[1] * point[0] + matrix[5] * point[1] + matrix[9] * point[2] + matrix[13],
            matrix[3] * point[0] + matrix[7] * point[1] + matrix[11] * point[2] + matrix[15],
        ];
        if clip[2] <= f32::EPSILON {
            return None;
        }
        Some(egui::pos2(
            rect.left() + (clip[0] / clip[2] * 0.5 + 0.5) * rect.width(),
            rect.top() + (0.5 - clip[1] / clip[2] * 0.5) * rect.height(),
        ))
    }

    fn ray(&self, rect: egui::Rect, position: egui::Pos2, aspect: f32) -> [f32; 3] {
        let ndc_x = (position.x - rect.left()) / rect.width().max(1.0) * 2.0 - 1.0;
        let ndc_y = 1.0 - (position.y - rect.top()) / rect.height().max(1.0) * 2.0;
        let half_fov = (self.fov_y * 0.5).tan();
        normalize(add(
            self.forward,
            add(
                scale(self.right, ndc_x * half_fov * aspect),
                scale(self.up, ndc_y * half_fov),
            ),
        ))
    }
}

#[derive(Clone, Copy, Debug)]
struct ProjectedSupport {
    selection: SupportSelection,
    position: egui::Pos2,
    depth: f32,
    origin: SupportOrigin,
}

fn support_markers(scene: &Scene, camera: &Camera, rect: egui::Rect) -> Vec<ProjectedSupport> {
    scene
        .models()
        .iter()
        .flat_map(|model| {
            model.world_supports().into_iter().filter_map(|support| {
                let position = camera.project(rect, support.position)?;
                Some(ProjectedSupport {
                    selection: SupportSelection {
                        model_id: model.id,
                        support_id: support.id,
                    },
                    position,
                    depth: camera.depth(support.position),
                    origin: support.origin,
                })
            })
        })
        .collect()
}

fn pick_support(markers: &[ProjectedSupport], pointer: egui::Pos2) -> Option<SupportSelection> {
    markers
        .iter()
        .filter_map(|marker| {
            let distance = marker.position.distance(pointer);
            (distance <= 14.0).then_some((distance, marker.depth, marker.selection))
        })
        .min_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.total_cmp(&right.1))
        })
        .map(|(_, _, selection)| selection)
}

fn paint_support_markers(
    painter: &egui::Painter,
    markers: &[ProjectedSupport],
    selected: Option<SupportSelection>,
) {
    for marker in markers {
        let is_selected = selected == Some(marker.selection);
        let color = if is_selected {
            theme::TEXT
        } else {
            match marker.origin {
                SupportOrigin::Auto => theme::ACCENT,
                SupportOrigin::Manual => theme::MUTED,
            }
        };
        painter.circle_filled(marker.position, if is_selected { 6.0 } else { 4.0 }, color);
        painter.circle_stroke(
            marker.position,
            if is_selected { 9.0 } else { 6.0 },
            egui::Stroke::new(1.0, theme::ACCENT_DARK),
        );
    }
}

#[derive(Clone, Copy, Debug)]
struct ProjectedDrain {
    selection: DrainSelection,
    position: egui::Pos2,
    depth: f32,
}

fn drain_markers(scene: &Scene, camera: &Camera, rect: egui::Rect) -> Vec<ProjectedDrain> {
    scene
        .models()
        .iter()
        .filter(|model| !model.hidden)
        .flat_map(|model| {
            model
                .hollowing_recipe
                .as_ref()
                .into_iter()
                .flat_map(|recipe| recipe.drains.iter().enumerate())
                .filter_map(move |(drain_index, drain)| {
                    let world = model.world_point(drain.center_mm);
                    Some(ProjectedDrain {
                        selection: DrainSelection {
                            model_id: model.id,
                            drain_index,
                        },
                        position: camera.project(rect, world)?,
                        depth: camera.depth(world),
                    })
                })
        })
        .collect()
}

fn pick_drain(markers: &[ProjectedDrain], pointer: egui::Pos2) -> Option<DrainSelection> {
    markers
        .iter()
        .filter_map(|marker| {
            let distance = marker.position.distance(pointer);
            (distance <= 14.0).then_some((distance, marker.depth, marker.selection))
        })
        .min_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.total_cmp(&right.1))
        })
        .map(|(_, _, selection)| selection)
}

fn paint_drain_markers(
    painter: &egui::Painter,
    markers: &[ProjectedDrain],
    selected: Option<DrainSelection>,
) {
    for marker in markers {
        let selected = selected == Some(marker.selection);
        painter.circle_filled(
            marker.position,
            if selected { 6.0 } else { 4.0 },
            if selected {
                theme::TEXT
            } else {
                egui::Color32::from_rgb(0x70, 0xC8, 0xD8)
            },
        );
        painter.circle_stroke(
            marker.position,
            if selected { 9.0 } else { 6.0 },
            egui::Stroke::new(1.0, theme::ACCENT_DARK),
        );
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceHit {
    pub model_id: ModelId,
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub triangle_index: usize,
}

fn pick_surface(
    models: &[SceneModel],
    camera: &Camera,
    rect: egui::Rect,
    position: egui::Pos2,
) -> Option<SurfaceHit> {
    let direction = camera.ray(rect, position, rect.width() / rect.height().max(1.0));
    models
        .iter()
        .filter(|model| !model.hidden)
        .flat_map(|model| {
            let mesh = model.world_mesh();
            mesh.tris
                .into_iter()
                .enumerate()
                .filter_map(move |(triangle_index, triangle)| {
                    ray_triangle(camera.eye, direction, triangle).map(|distance| {
                        (
                            distance,
                            SurfaceHit {
                                model_id: model.id,
                                position: add(camera.eye, scale(direction, distance)),
                                normal: normalize(cross(
                                    sub(triangle[1], triangle[0]),
                                    sub(triangle[2], triangle[0]),
                                )),
                                triangle_index,
                            },
                        )
                    })
                })
        })
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, hit)| hit)
}

fn ray_triangle(origin: [f32; 3], direction: [f32; 3], triangle: [[f32; 3]; 3]) -> Option<f32> {
    let edge_a = sub(triangle[1], triangle[0]);
    let edge_b = sub(triangle[2], triangle[0]);
    let p = cross(direction, edge_b);
    let determinant = dot(edge_a, p);
    if determinant.abs() <= 0.000001 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let t = sub(origin, triangle[0]);
    let u = dot(t, p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(t, edge_a);
    let v = dot(direction, q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = dot(edge_b, q) * inverse;
    (distance >= 0.0).then_some(distance)
}

struct GizmoGeometry {
    center_world: [f32; 3],
    center_screen: egui::Pos2,
    mode: GizmoMode,
    shift: bool,
    rings: [Vec<egui::Pos2>; 3],
    arrows: [[egui::Pos2; 2]; 2],
    handles: Vec<egui::Pos2>,
}

impl GizmoGeometry {
    fn new(
        scene: &Scene,
        camera: &Camera,
        rect: egui::Rect,
        mode: GizmoMode,
        shift: bool,
    ) -> Option<Self> {
        scene.selected_model()?;
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for model in scene.selected_models() {
            let (model_lo, model_hi) = model.world_bounds();
            for axis in 0..3 {
                lo[axis] = lo[axis].min(model_lo[axis]);
                hi[axis] = hi[axis].max(model_hi[axis]);
            }
        }
        let center_world = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
        let center_screen = camera.project(rect, center_world)?;
        let model_size = (0..3)
            .map(|axis| hi[axis] - lo[axis])
            .fold(0.0_f32, f32::max);
        let radius =
            (model_size * 0.75).max(camera.depth(center_world) * (camera.fov_y * 0.5).tan() * 0.22);
        let rings = std::array::from_fn(|axis| {
            let (_, u, v) = axis_basis(axis);
            (0..=64)
                .filter_map(|index| {
                    let angle = index as f32 / 64.0 * std::f32::consts::TAU;
                    let point = add(
                        center_world,
                        add(
                            scale(u, radius * angle.cos()),
                            scale(v, radius * angle.sin()),
                        ),
                    );
                    camera.project(rect, point)
                })
                .collect()
        });
        let arrows = std::array::from_fn(|axis| {
            let mut direction = [0.0; 3];
            direction[axis] = radius;
            let end = camera
                .project(rect, add(center_world, direction))
                .unwrap_or(center_screen);
            [center_screen, end]
        });
        let mut handles = Vec::with_capacity(8);
        for x in [lo[0], hi[0]] {
            for y in [lo[1], hi[1]] {
                for z in [lo[2], hi[2]] {
                    if let Some(position) = camera.project(rect, [x, y, z]) {
                        handles.push(position);
                    }
                }
            }
        }
        Some(Self {
            center_world,
            center_screen,
            mode,
            shift,
            rings,
            arrows,
            handles,
        })
    }

    fn hit(&self, position: egui::Pos2) -> Option<GizmoHit> {
        if self.mode == GizmoMode::Scale
            && !self.shift
            && self
                .handles
                .iter()
                .any(|handle| handle.distance(position) <= 9.0)
        {
            return Some(GizmoHit::Scale);
        }
        if self.mode == GizmoMode::Rotate || self.shift {
            let ring_hit = self
                .rings
                .iter()
                .enumerate()
                .filter_map(|(axis, points)| {
                    points
                        .windows(2)
                        .map(|segment| line_distance(position, segment[0], segment[1]))
                        .min_by(f32::total_cmp)
                        .map(|distance| (distance, axis))
                })
                .min_by(|left, right| left.0.total_cmp(&right.0));
            if let Some((distance, axis)) = ring_hit {
                if distance <= 8.0 {
                    return Some(GizmoHit::Rotate(axis));
                }
            }
        }
        if self.mode == GizmoMode::Move && !self.shift {
            for (axis, arrow) in self.arrows.iter().enumerate() {
                if line_distance(position, arrow[0], arrow[1]) <= 8.0 {
                    return Some(GizmoHit::Move(Some(axis)));
                }
            }
        }
        None
    }
}

fn should_show_gizmo(
    manual_supports: bool,
    measuring: bool,
    pointer_over_selected: bool,
    dragging: bool,
) -> bool {
    !manual_supports && !measuring && (pointer_over_selected || dragging)
}

fn paint_gizmo(painter: &egui::Painter, gizmo: &GizmoGeometry, mode: GizmoMode, shift: bool) {
    if mode == GizmoMode::Move && !shift {
        for (axis, arrow) in gizmo.arrows.iter().enumerate() {
            paint_arrow(painter, arrow[0], arrow[1], axis_color(axis));
        }
    }
    if mode == GizmoMode::Rotate || shift {
        for (axis, points) in gizmo.rings.iter().enumerate() {
            painter.add(egui::Shape::line(
                points.clone(),
                egui::Stroke::new(1.25, axis_color(axis)),
            ));
        }
        painter.circle_stroke(
            gizmo.center_screen,
            3.0,
            egui::Stroke::new(
                1.0,
                egui::Color32::from_rgba_unmultiplied(0xD6, 0xD6, 0xD9, 160),
            ),
        );
    }
    if mode == GizmoMode::Scale && !shift {
        for handle in &gizmo.handles {
            let rect = egui::Rect::from_center_size(*handle, egui::vec2(9.0, 9.0));
            painter.rect_filled(
                rect,
                1.0,
                egui::Color32::from_rgba_unmultiplied(0xD6, 0xD6, 0xD9, 150),
            );
            painter.rect_stroke(
                rect,
                1.0,
                egui::Stroke::new(1.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn paint_arrow(painter: &egui::Painter, start: egui::Pos2, end: egui::Pos2, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.5, color);
    painter.line_segment([start, end], stroke);
    let direction = (end - start).normalized();
    let side = egui::vec2(-direction.y, direction.x);
    painter.line_segment([end, end - direction * 9.0 + side * 4.0], stroke);
    painter.line_segment([end, end - direction * 9.0 - side * 4.0], stroke);
}

fn axis_color(axis: usize) -> egui::Color32 {
    match axis {
        0 => egui::Color32::from_rgba_unmultiplied(0xE5, 0x53, 0x53, 170),
        1 => egui::Color32::from_rgba_unmultiplied(0x62, 0xC7, 0x72, 170),
        _ => egui::Color32::from_rgba_unmultiplied(0x4F, 0x8D, 0xE8, 170),
    }
}

fn line_distance(point: egui::Pos2, start: egui::Pos2, end: egui::Pos2) -> f32 {
    let segment = end - start;
    let fraction = if segment.length_sq() > f32::EPSILON {
        ((point - start).dot(segment) / segment.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (point - (start + segment * fraction)).length()
}

#[allow(clippy::too_many_arguments)]
fn begin_gizmo_drag(
    scene: &Scene,
    camera: &Camera,
    rect: egui::Rect,
    mode: GizmoMode,
    shift: bool,
    gizmo: Option<&GizmoGeometry>,
    position: egui::Pos2,
    state: &mut GizmoState,
    event: &mut ViewportEvent,
) {
    let hit = gizmo.and_then(|gizmo| gizmo.hit(position));
    let picked = if hit.is_some() {
        scene.selected()
    } else {
        pick_model(scene.models(), camera, rect, position)
    };
    let Some(id) = picked else {
        return;
    };
    let Some(model) = scene.model(id) else {
        return;
    };
    event.selected = Some(ModelSelection {
        id,
        ctrl: false,
        shift: false,
        keep_selection: scene.is_selected(id),
    });
    let original = model.transform;
    let operation = if shift {
        Some(GizmoHit::Rotate(match hit {
            Some(GizmoHit::Rotate(axis)) => axis,
            _ => 2,
        }))
    } else {
        hit.or(match mode {
            GizmoMode::Move => Some(GizmoHit::Move(None)),
            GizmoMode::Rotate => Some(GizmoHit::Rotate(2)),
            GizmoMode::Scale => Some(GizmoHit::Scale),
        })
    };
    state.drag = match operation {
        Some(GizmoHit::Move(axis)) => ray_plane(camera, rect, position, [0.0, 0.0, 1.0], [0.0; 3])
            .map(|start| GizmoDrag::Move {
                id,
                original,
                start,
                axis,
            }),
        Some(GizmoHit::Rotate(axis)) => {
            let center = gizmo.map_or(original.position, |gizmo| gizmo.center_world);
            rotation_pointer_angle(camera, rect, position, center, axis).map(|start_angle| {
                GizmoDrag::Rotate {
                    id,
                    original,
                    axis,
                    center,
                    start_angle,
                }
            })
        }
        Some(GizmoHit::Scale) => {
            let center = gizmo.map_or(rect.center(), |gizmo| gizmo.center_screen);
            Some(GizmoDrag::Scale {
                id,
                original,
                center,
                start_distance: center.distance(position).max(1.0),
            })
        }
        None => None,
    };
}

fn update_gizmo_drag(
    drag: GizmoDrag,
    camera: &Camera,
    rect: egui::Rect,
    position: egui::Pos2,
) -> Option<TransformEdit> {
    match drag {
        GizmoDrag::Move {
            id,
            original,
            start,
            axis,
        } => {
            let current = ray_plane(camera, rect, position, [0.0, 0.0, 1.0], [0.0; 3])?;
            let mut transform = original;
            transform.position = table_drag_position(start, current, original.position, axis);
            Some(TransformEdit { id, transform })
        }
        GizmoDrag::Rotate {
            id,
            original,
            axis,
            center,
            start_angle,
        } => {
            let angle = rotation_pointer_angle(camera, rect, position, center, axis)?;
            let delta = normalize_angle(angle - start_angle).to_degrees();
            let mut transform = original;
            transform.rotation_deg[axis] += snap_rotation(delta, 15.0);
            Some(TransformEdit { id, transform })
        }
        GizmoDrag::Scale {
            id,
            original,
            center,
            start_distance,
        } => {
            let mut transform = original;
            transform.scale_percent = uniform_scale(
                start_distance,
                center.distance(position),
                original.scale_percent,
            );
            Some(TransformEdit { id, transform })
        }
    }
}

fn table_drag_position(
    start: [f32; 3],
    current: [f32; 3],
    original: [f32; 3],
    axis: Option<usize>,
) -> [f32; 3] {
    let delta = sub(current, start);
    let mut position = original;
    match axis {
        Some(axis) if axis < 2 => position[axis] += delta[axis],
        Some(_) => {}
        None => {
            position[0] += delta[0];
            position[1] += delta[1];
        }
    }
    position
}

fn snap_rotation(angle_degrees: f32, increment_degrees: f32) -> f32 {
    if increment_degrees > 0.0 && increment_degrees.is_finite() {
        (angle_degrees / increment_degrees).round() * increment_degrees
    } else {
        angle_degrees
    }
}

fn uniform_scale(start_distance: f32, current_distance: f32, original: [f32; 3]) -> [f32; 3] {
    let ratio = if start_distance > f32::EPSILON {
        current_distance / start_distance
    } else {
        1.0
    };
    original.map(|scale| {
        let magnitude = (scale.abs() * ratio).clamp(1.0, 10000.0);
        magnitude.copysign(scale)
    })
}

fn ray_plane(
    camera: &Camera,
    rect: egui::Rect,
    position: egui::Pos2,
    normal: [f32; 3],
    center: [f32; 3],
) -> Option<[f32; 3]> {
    let direction = camera.ray(rect, position, rect.width() / rect.height().max(1.0));
    let denominator = dot(direction, normal);
    if denominator.abs() <= f32::EPSILON {
        return None;
    }
    let distance = dot(sub(center, camera.eye), normal) / denominator;
    (distance >= 0.0).then(|| add(camera.eye, scale(direction, distance)))
}

fn rotation_pointer_angle(
    camera: &Camera,
    rect: egui::Rect,
    position: egui::Pos2,
    center: [f32; 3],
    axis: usize,
) -> Option<f32> {
    let (normal, u, v) = axis_basis(axis);
    let point = ray_plane(camera, rect, position, normal, center)?;
    let relative = sub(point, center);
    Some(dot(relative, v).atan2(dot(relative, u)))
}

fn axis_basis(axis: usize) -> ([f32; 3], [f32; 3], [f32; 3]) {
    match axis {
        0 => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        1 => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        _ => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    }
}

fn normalize_angle(angle: f32) -> f32 {
    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

fn pick_model(
    models: &[SceneModel],
    camera: &Camera,
    rect: egui::Rect,
    position: egui::Pos2,
) -> Option<ModelId> {
    let aspect = rect.width() / rect.height().max(1.0);
    let direction = camera.ray(rect, position, aspect);
    models
        .iter()
        .filter(|model| !model.hidden)
        .filter_map(|model| {
            let (lo, hi) = model.world_bounds();
            ray_aabb(camera.eye, direction, lo, hi).map(|distance| (distance, model.id))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, id)| id)
}

fn ray_aabb(origin: [f32; 3], direction: [f32; 3], lo: [f32; 3], hi: [f32; 3]) -> Option<f32> {
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        if direction[axis].abs() < f32::EPSILON {
            if origin[axis] < lo[axis] || origin[axis] > hi[axis] {
                return None;
            }
            continue;
        }
        let first = (lo[axis] - origin[axis]) / direction[axis];
        let second = (hi[axis] - origin[axis]) / direction[axis];
        near = near.max(first.min(second));
        far = far.min(first.max(second));
        if near > far {
            return None;
        }
    }
    (far >= 0.0).then_some(near.max(0.0))
}

fn color32(color: [u8; 3]) -> egui::Color32 {
    egui::Color32::from_rgb(color[0], color[1], color[2])
}

fn linear_color(color: [u8; 3]) -> [f32; 4] {
    [
        f32::from(color[0]) / 255.0,
        f32::from(color[1]) / 255.0,
        f32::from(color[2]) / 255.0,
        1.0,
    ]
}

fn lighten(color: [f32; 4]) -> [f32; 4] {
    [
        color[0] + (1.0 - color[0]) * 0.35,
        color[1] + (1.0 - color[1]) * 0.35,
        color[2] + (1.0 - color[2]) * 0.35,
        color[3],
    ]
}

fn lighting_uniform(settings: &ViewSettings) -> [f32; 4] {
    let settings = settings.clone().sanitized();
    let direction = normalize(settings.light_direction);
    [
        direction[0],
        direction[1],
        direction[2],
        settings.light_intensity,
    ]
}

fn paint_measurement(
    painter: &egui::Painter,
    camera: &Camera,
    rect: egui::Rect,
    measurement: &Measurement,
) {
    for sample in measurement.samples() {
        if let Some(position) = camera.project(rect, sample.position) {
            painter.circle_filled(position, 4.0, theme::ACCENT);
            painter.circle_stroke(position, 7.0, egui::Stroke::new(1.0, theme::TEXT));
        }
    }
    let Some(result) = measurement.result() else {
        return;
    };
    let label = match result.value {
        MeasurementValue::PointPoint { distance_mm, .. }
        | MeasurementValue::PointPlane { distance_mm, .. } => format!("{distance_mm:.3} mm"),
        MeasurementValue::PlanePlane {
            angle_degrees,
            distance_mm,
        } => distance_mm.map_or_else(
            || format!("{angle_degrees:.2}°"),
            |distance| format!("{angle_degrees:.2}° · {distance:.3} mm"),
        ),
    };
    let label_position = result
        .ruler
        .and_then(|(start, end)| {
            let start = camera.project(rect, start)?;
            let end = camera.project(rect, end)?;
            painter.line_segment([start, end], egui::Stroke::new(2.0, theme::ACCENT));
            Some((start + end.to_vec2()) * 0.5)
        })
        .or_else(|| {
            measurement
                .samples()
                .last()
                .and_then(|sample| camera.project(rect, sample.position))
        });
    if let Some(position) = label_position {
        painter.text(
            position + egui::vec2(0.0, -10.0),
            egui::Align2::CENTER_BOTTOM,
            label,
            egui::FontId::proportional(12.0),
            theme::ACCENT,
        );
    }
}

fn push_build_volume(
    vertices: &mut Vec<Vertex>,
    plate: [f32; 2],
    height: f32,
    settings: &ViewSettings,
) {
    push_quad(
        vertices,
        [0.0, 0.0, -0.08],
        [plate[0], 0.0, -0.08],
        [plate[0], plate[1], -0.08],
        [0.0, plate[1], -0.08],
        linear_color(settings.platform_color),
    );
    let line_width = plate[0].max(plate[1]) / 900.0;
    let grid_color = linear_color(settings.grid_color);
    if settings.show_grid {
        for index in 1..=(plate[0] / settings.grid_spacing_mm).ceil() as u32 {
            let x = index as f32 * settings.grid_spacing_mm;
            if x < plate[0] {
                push_world_line(
                    vertices,
                    [x, 0.0, -0.03],
                    [x, plate[1], -0.03],
                    line_width,
                    grid_color,
                );
            }
        }
        for index in 1..=(plate[1] / settings.grid_spacing_mm).ceil() as u32 {
            let y = index as f32 * settings.grid_spacing_mm;
            if y < plate[1] {
                push_world_line(
                    vertices,
                    [0.0, y, -0.02],
                    [plate[0], y, -0.02],
                    line_width,
                    grid_color,
                );
            }
        }
    }
    let bottom = [
        [0.0, 0.0, 0.0],
        [plate[0], 0.0, 0.0],
        [plate[0], plate[1], 0.0],
        [0.0, plate[1], 0.0],
    ];
    for (index, start) in bottom.iter().enumerate() {
        let end = bottom[(index + 1) % bottom.len()];
        push_world_line(
            vertices,
            *start,
            end,
            line_width * 1.6,
            [0.78, 0.64, 0.30, 1.0],
        );
        let top = [start[0], start[1], height];
        push_world_line(
            vertices,
            *start,
            top,
            line_width * 1.4,
            [0.34, 0.36, 0.40, 1.0],
        );
        push_world_line(
            vertices,
            top,
            [end[0], end[1], height],
            line_width * 1.4,
            [0.34, 0.36, 0.40, 1.0],
        );
    }
    let marker = 10.0_f32.min(plate[0] * 0.2).min(plate[1] * 0.2);
    push_world_line(
        vertices,
        [0.0; 3],
        [marker, 0.0, 0.0],
        line_width * 3.0,
        [0.9, 0.2, 0.2, 1.0],
    );
    push_world_line(
        vertices,
        [0.0; 3],
        [0.0, marker, 0.0],
        line_width * 3.0,
        [0.3, 0.8, 0.4, 1.0],
    );
    push_world_line(
        vertices,
        [0.0; 3],
        [0.0, 0.0, marker],
        line_width * 3.0,
        [0.3, 0.55, 0.95, 1.0],
    );
    let center_x = plate[0] * 0.5;
    push_quad(
        vertices,
        [center_x - marker * 0.25, 0.0, 0.02],
        [center_x + marker * 0.25, 0.0, 0.02],
        [center_x, marker * 0.45, 0.02],
        [center_x, 0.0, 0.02],
        [0.95, 0.7, 0.2, 1.0],
    );
}

fn push_world_line(
    vertices: &mut Vec<Vertex>,
    start: [f32; 3],
    end: [f32; 3],
    width: f32,
    color: [f32; 4],
) {
    let direction = normalize(sub(end, start));
    let mut side = cross(direction, [0.0, 0.0, 1.0]);
    if dot(side, side) <= f32::EPSILON {
        side = cross(direction, [0.0, 1.0, 0.0]);
    }
    let offset = scale(normalize(side), width);
    push_quad(
        vertices,
        sub(start, offset),
        add(start, offset),
        add(end, offset),
        sub(end, offset),
        color,
    );
}

#[allow(clippy::too_many_arguments)]
fn build_vertices(
    plate: [f32; 2],
    build_height_mm: f32,
    models: &[SceneModel],
    selected: &[ModelId],
    active: Option<ModelId>,
    out_of_bounds: &[ModelId],
    highlights: &HighlightMap,
    collision_highlights: &CollisionHighlightMap,
    thickness_heatmap: Option<&ThicknessHeatMap>,
    settings: &ViewSettings,
    camera: &Camera,
    show_supports: bool,
    selected_support: Option<SupportSelection>,
    support_profile: SupportProfile,
    section: [f32; 8],
    section_caps: &HashMap<ModelId, Vec<[[f32; 3]; 3]>>,
) -> Vec<Vertex> {
    let mut vertices = Vec::new();
    push_build_volume(&mut vertices, plate, build_height_mm, settings);
    let mut triangles = Vec::new();
    for model in models.iter().filter(|model| !model.hidden) {
        let outside = out_of_bounds.contains(&model.id);
        let model_color = linear_color(settings.model_color);
        let base_color = if outside {
            [0.95, 0.08, 0.12, 1.0]
        } else if active == Some(model.id) {
            lighten(model_color)
        } else if selected.contains(&model.id) {
            [0.78, 0.64, 0.30, 1.0]
        } else {
            model_color
        };
        let world_mesh = model.world_mesh();
        for (index, triangle) in world_mesh.tris.iter().enumerate() {
            if section[4] > 0.5
                && triangle.iter().all(|point| {
                    (dot(*point, [section[0], section[1], section[2]]) - section[3]).abs() <= 0.001
                })
            {
                continue;
            }
            let colliding = collision_highlights
                .get(&model.id)
                .and_then(|faces| faces.get(index))
                .copied()
                .unwrap_or(false);
            let face_thickness = thickness_heatmap
                .filter(|heatmap| heatmap.model_id == model.id)
                .and_then(|heatmap| heatmap.face_thickness_mm.get(index))
                .copied()
                .flatten();
            if !outside && !colliding {
                if let (Some(heatmap), Some(values)) = (thickness_heatmap, face_thickness) {
                    let colors = values.map(|value| {
                        thickness_color(value, heatmap.threshold_mm, heatmap.maximum_mm)
                    });
                    push_render_triangle_with_colors(&mut triangles, camera, *triangle, colors);
                    continue;
                }
            }
            let region = model
                .support_regions
                .iter()
                .find(|region| region.triangles.contains(&(index as u32)));
            let color = if outside {
                base_color
            } else if colliding {
                [1.0, 0.12, 0.48, 1.0]
            } else if let Some(region) = region {
                match region.kind {
                    crate::support_regions::SupportRegionKind::Enforcer => [0.10, 0.82, 0.42, 1.0],
                    crate::support_regions::SupportRegionKind::Blocker => [0.92, 0.16, 0.28, 1.0],
                }
            } else {
                match highlights
                    .get(&model.id)
                    .and_then(|faces| faces.get(index))
                    .copied()
                    .unwrap_or_default()
                {
                    FaceHighlight::None => base_color,
                    FaceHighlight::Overhang => [1.0, 0.32, 0.08, 1.0],
                    FaceHighlight::Island => [1.0, 0.08, 0.18, 1.0],
                    FaceHighlight::Suction => [0.10, 0.72, 0.92, 1.0],
                }
            };
            push_render_triangle(&mut triangles, camera, *triangle, color);
        }
        if let Some(caps) = section_caps.get(&model.id) {
            for triangle in caps {
                push_render_triangle(&mut triangles, camera, *triangle, [0.88, 0.56, 0.18, 1.0]);
            }
        }
        if show_supports {
            let supports = model.world_supports();
            let points: Vec<_> = supports
                .iter()
                .enumerate()
                .map(|(index, support)| lumislice_supports::SupportPoint {
                    position: support.position,
                    level: support.level,
                    parameters: support.parameters,
                    link_to: support.link_to.and_then(|target| {
                        supports
                            .iter()
                            .position(|candidate| candidate.id == target)
                            .filter(|target| *target != index)
                    }),
                })
                .collect();
            if support_profile.structure == SupportStructure::Pillars
                && !support_profile.crosslinks
                && !points.iter().any(|point| {
                    point.link_to.is_some()
                        || point
                            .parameters
                            .is_some_and(|profile| profile.structure != SupportStructure::Pillars)
                })
            {
                for support in supports {
                    let selection = SupportSelection {
                        model_id: model.id,
                        support_id: support.id,
                    };
                    let color = if selected_support == Some(selection) {
                        [0.90, 0.86, 0.80, 1.0]
                    } else {
                        match support.origin {
                            SupportOrigin::Auto => [0.60, 0.48, 0.24, 1.0],
                            SupportOrigin::Manual => [0.58, 0.60, 0.64, 1.0],
                        }
                    };
                    push_support_preview(
                        &mut triangles,
                        camera,
                        &support,
                        support_profile,
                        0.0,
                        color,
                    );
                }
            } else if let Ok(network) = lumislice_supports::build_support_network_with_profile(
                &world_mesh,
                &points,
                0.0,
                support_profile,
            ) {
                for segment in network.segments {
                    push_segment_preview(&mut triangles, camera, segment, [0.60, 0.36, 0.78, 1.0]);
                }
            }
        }
    }
    triangles.sort_by(|left, right| right.0.total_cmp(&left.0));
    for (_, triangle, normal, colors) in triangles {
        for (position, color) in triangle.into_iter().zip(colors) {
            vertices.push(Vertex {
                position,
                normal,
                color,
            });
        }
    }
    vertices
}

type RenderTriangle = (f32, [[f32; 3]; 3], [f32; 3], [[f32; 4]; 3]);

fn thickness_color(value: f32, threshold: f32, maximum: f32) -> [f32; 4] {
    let red = [1.0, 0.04, 0.02];
    let yellow = [1.0, 0.68, 0.04];
    let blue = [0.04, 0.52, 0.95];
    let color: [f32; 3] = if value <= threshold {
        let fraction = (value / threshold.max(0.001)).clamp(0.0, 1.0);
        std::array::from_fn(|axis| red[axis] + (yellow[axis] - red[axis]) * fraction)
    } else {
        let fraction = ((value - threshold) / (maximum - threshold).max(0.001)).clamp(0.0, 1.0);
        std::array::from_fn(|axis| yellow[axis] + (blue[axis] - yellow[axis]) * fraction)
    };
    [color[0], color[1], color[2], 1.0]
}

fn push_render_triangle(
    triangles: &mut Vec<RenderTriangle>,
    camera: &Camera,
    triangle: [[f32; 3]; 3],
    color: [f32; 4],
) {
    push_render_triangle_with_colors(triangles, camera, triangle, [color; 3]);
}

fn push_render_triangle_with_colors(
    triangles: &mut Vec<RenderTriangle>,
    camera: &Camera,
    triangle: [[f32; 3]; 3],
    colors: [[f32; 4]; 3],
) {
    let normal = normalize(cross(
        sub(triangle[1], triangle[0]),
        sub(triangle[2], triangle[0]),
    ));
    let center = scale(add(add(triangle[0], triangle[1]), triangle[2]), 1.0 / 3.0);
    triangles.push((camera.depth(center), triangle, normal, colors));
}

fn push_support_preview(
    triangles: &mut Vec<RenderTriangle>,
    camera: &Camera,
    support: &SceneSupport,
    global_profile: SupportProfile,
    platform_z: f32,
    color: [f32; 4],
) {
    let profile = support.parameters.unwrap_or(global_profile);
    let tip_start = (support.position[2] - profile.contact_tip_length_mm).max(platform_z);
    push_frustum(
        triangles,
        camera,
        support.position,
        platform_z,
        tip_start,
        profile.pillar_diameter_mm * 0.5,
        profile.pillar_diameter_mm * 0.5,
        color,
    );
    push_frustum(
        triangles,
        camera,
        support.position,
        tip_start,
        support.position[2] + profile.contact_depth_mm,
        profile.contact_tip_diameter_mm * 0.5,
        profile.contact_diameter_mm * 0.5,
        color,
    );
}

fn push_segment_preview(
    triangles: &mut Vec<RenderTriangle>,
    camera: &Camera,
    segment: SupportSegment,
    color: [f32; 4],
) {
    let delta = sub(segment.end, segment.start);
    if dot(delta, delta) <= 1.0e-8 {
        return;
    }
    let direction = normalize(delta);
    let helper = if direction[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = normalize(cross(direction, helper));
    let v = normalize(cross(direction, u));
    const SIDES: usize = 16;
    for index in 0..SIDES {
        let angle_a = index as f32 / SIDES as f32 * std::f32::consts::TAU;
        let angle_b = (index + 1) as f32 / SIDES as f32 * std::f32::consts::TAU;
        let point = |center: [f32; 3], radius: f32, angle: f32| {
            add(
                center,
                add(
                    scale(u, radius * angle.cos()),
                    scale(v, radius * angle.sin()),
                ),
            )
        };
        let a = point(segment.start, segment.start_radius_mm, angle_a);
        let b = point(segment.start, segment.start_radius_mm, angle_b);
        let c = point(segment.end, segment.end_radius_mm, angle_b);
        let d = point(segment.end, segment.end_radius_mm, angle_a);
        push_render_triangle(triangles, camera, [a, b, c], color);
        push_render_triangle(triangles, camera, [a, c, d], color);
        push_render_triangle(triangles, camera, [segment.end, d, c], color);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_frustum(
    triangles: &mut Vec<RenderTriangle>,
    camera: &Camera,
    center: [f32; 3],
    bottom_z: f32,
    top_z: f32,
    bottom_radius: f32,
    top_radius: f32,
    color: [f32; 4],
) {
    if top_z - bottom_z <= 0.0001 {
        return;
    }
    const SEGMENTS: usize = 16;
    for index in 0..SEGMENTS {
        let angle_a = index as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let angle_b = (index + 1) as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let point = |z: f32, radius: f32, angle: f32| {
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
                z,
            ]
        };
        let bottom_a = point(bottom_z, bottom_radius, angle_a);
        let bottom_b = point(bottom_z, bottom_radius, angle_b);
        let top_a = point(top_z, top_radius, angle_a);
        let top_b = point(top_z, top_radius, angle_b);
        push_render_triangle(triangles, camera, [bottom_a, bottom_b, top_b], color);
        push_render_triangle(triangles, camera, [bottom_a, top_b, top_a], color);
        push_render_triangle(
            triangles,
            camera,
            [[center[0], center[1], top_z], top_a, top_b],
            color,
        );
    }
}

fn push_quad(
    vertices: &mut Vec<Vertex>,
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
    d: [f32; 3],
    color: [f32; 4],
) {
    for position in [a, b, c, a, c, d] {
        vertices.push(Vertex {
            position,
            normal: [0.0, 0.0, 1.0],
            color,
        });
    }
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(value: [f32; 3], factor: f32) -> [f32; 3] {
    [value[0] * factor, value[1] * factor, value[2] * factor]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(value: [f32; 3]) -> [f32; 3] {
    let length = dot(value, value).sqrt();
    if length > f32::EPSILON {
        scale(value, 1.0 / length)
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> [f32; 16] {
    let forward = normalize(sub(target, eye));
    let side = normalize(cross(forward, up));
    let up = cross(side, forward);
    [
        side[0],
        up[0],
        -forward[0],
        0.0,
        side[1],
        up[1],
        -forward[1],
        0.0,
        side[2],
        up[2],
        -forward[2],
        0.0,
        -dot(side, eye),
        -dot(up, eye),
        dot(forward, eye),
        1.0,
    ]
}

fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> [f32; 16] {
    let focal = 1.0 / (fov_y * 0.5).tan();
    [
        focal / aspect.max(0.01),
        0.0,
        0.0,
        0.0,
        0.0,
        focal,
        0.0,
        0.0,
        0.0,
        0.0,
        far / (near - far),
        -1.0,
        0.0,
        0.0,
        near * far / (near - far),
        0.0,
    ]
}

fn multiply(left: [f32; 16], right: [f32; 16]) -> [f32; 16] {
    let mut output = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            output[column * 4 + row] = (0..4)
                .map(|index| left[index * 4 + row] * right[column * 4 + index])
                .sum();
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ray_aabb_returns_the_nearest_intersection_and_rejects_misses() {
        let distance = ray_aabb(
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, -1.0, -1.0],
            [4.0, 1.0, 1.0],
        );
        assert_eq!(distance, Some(2.0));
        assert_eq!(
            ray_aabb(
                [0.0, 2.0, 0.0],
                [1.0, 0.0, 0.0],
                [2.0, -1.0, -1.0],
                [4.0, 1.0, 1.0],
            ),
            None
        );
    }

    #[test]
    fn table_drag_maps_screen_plane_hits_to_xy_without_changing_height() {
        let original = [40.0, 30.0, 7.0];
        let position = table_drag_position([10.0, 12.0, 0.0], [17.5, 8.0, 0.0], original, None);
        assert_eq!(position, [47.5, 26.0, 7.0]);
        let x_only = table_drag_position([10.0, 12.0, 0.0], [17.5, 8.0, 0.0], original, Some(0));
        assert_eq!(x_only, [47.5, 30.0, 7.0]);
    }

    #[test]
    fn rotation_snaps_to_fifteen_degrees_in_both_directions() {
        for (input, expected) in [
            (0.0, 0.0),
            (7.49, 0.0),
            (7.5, 15.0),
            (14.0, 15.0),
            (16.0, 15.0),
            (44.0, 45.0),
            (-8.0, -15.0),
            (-22.4, -15.0),
        ] {
            assert_eq!(snap_rotation(input, 15.0), expected, "input {input}");
        }
    }

    #[test]
    fn corner_scale_is_uniform_and_respects_limits() {
        assert_eq!(
            uniform_scale(20.0, 30.0, [80.0, 90.0, 100.0]),
            [120.0, 135.0, 150.0]
        );
        assert_eq!(uniform_scale(20.0, 0.0, [80.0, 90.0, 100.0]), [1.0; 3]);
        assert_eq!(uniform_scale(0.0, 20.0, [100.0; 3]), [100.0; 3]);
        assert_eq!(
            uniform_scale(20.0, 30.0, [-80.0, 90.0, 100.0]),
            [-120.0, 135.0, 150.0]
        );
        assert_eq!(uniform_scale(20.0, 0.0, [-80.0; 3]), [-1.0; 3]);
    }

    #[test]
    fn support_marker_hit_uses_click_radius_and_nearest_marker() {
        let selection = |support_id| SupportSelection {
            model_id: 1,
            support_id,
        };
        let markers = [
            ProjectedSupport {
                selection: selection(10),
                position: egui::pos2(100.0, 100.0),
                depth: 20.0,
                origin: SupportOrigin::Auto,
            },
            ProjectedSupport {
                selection: selection(11),
                position: egui::pos2(108.0, 100.0),
                depth: 10.0,
                origin: SupportOrigin::Manual,
            },
        ];
        assert_eq!(
            pick_support(&markers, egui::pos2(103.0, 100.0)),
            Some(selection(10))
        );
        assert_eq!(
            pick_support(&markers, egui::pos2(107.0, 100.0)),
            Some(selection(11))
        );
        assert_eq!(pick_support(&markers, egui::pos2(130.0, 100.0)), None);
    }

    #[test]
    fn surface_ray_returns_exact_triangle_hit_and_rejects_misses() {
        let triangle = [[0.0, 0.0, 2.0], [2.0, 0.0, 2.0], [0.0, 2.0, 2.0]];
        assert_eq!(
            ray_triangle([0.25, 0.25, 0.0], [0.0, 0.0, 1.0], triangle),
            Some(2.0)
        );
        assert_eq!(
            ray_triangle([1.5, 1.5, 0.0], [0.0, 0.0, 1.0], triangle),
            None
        );
    }

    #[test]
    fn gizmo_is_hidden_until_model_hover_or_drag() {
        assert!(!should_show_gizmo(false, false, false, false));
        assert!(should_show_gizmo(false, false, true, false));
        assert!(should_show_gizmo(false, false, false, true));
        assert!(!should_show_gizmo(true, false, true, true));
        assert!(!should_show_gizmo(false, true, true, true));
    }

    #[test]
    fn projection_picking_and_plane_coordinates_round_trip() {
        let camera = Camera::new([100.0, 80.0], 100.0, &[], Orbit::default(), 800.0 / 600.0);
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(800.0, 600.0));
        let world = [48.0, 37.0, 12.0];
        let screen = camera.project(rect, world).unwrap();
        let direction = camera.ray(rect, screen, 800.0 / 600.0);
        let distance = dot(sub(world, camera.eye), direction);
        let reconstructed = add(camera.eye, scale(direction, distance));
        for axis in 0..3 {
            assert!((reconstructed[axis] - world[axis]).abs() < 0.001);
        }
        let plane_hit = ray_plane(&camera, rect, screen, camera.forward, world).unwrap();
        for axis in 0..3 {
            assert!((plane_hit[axis] - world[axis]).abs() < 0.001);
        }
    }

    #[test]
    fn surface_picking_returns_world_position_and_face_normal() {
        let mesh = Arc::new(lumislice_slice::Mesh {
            tris: vec![[[40.0, 40.0, 0.0], [60.0, 40.0, 0.0], [50.0, 60.0, 0.0]]],
        });
        let model = SceneModel {
            id: 7,
            name: "Triangle".into(),
            source: None,
            label_base_mesh: Arc::clone(&mesh),
            preparation_base_mesh: Arc::clone(&mesh),
            hollowing_recipe: None,
            mesh,
            labels: Vec::new(),
            transform: Transform {
                position: [50.0, 50.0, 0.0],
                ..Transform::default()
            },
            supports: Vec::new(),
            support_regions: Vec::new(),
            hidden: false,
            stack_spacer: false,
        };
        let models = [model];
        let camera = Camera::new([100.0, 80.0], 100.0, &models, Orbit::default(), 4.0 / 3.0);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let centroid = [50.0, 140.0 / 3.0, 0.0];
        let screen = camera.project(rect, centroid).unwrap();
        let hit = pick_surface(&models, &camera, rect, screen).unwrap();
        assert_eq!(hit.model_id, 7);
        for axis in 0..3 {
            assert!((hit.position[axis] - centroid[axis]).abs() < 0.001);
            assert!((hit.normal[axis] - [0.0, 0.0, 1.0][axis]).abs() < 0.0001);
        }
    }

    #[test]
    fn build_volume_vertices_follow_grid_color_spacing_and_visibility() {
        let mut settings = ViewSettings {
            grid_color: [12, 34, 56],
            grid_spacing_mm: 10.0,
            ..ViewSettings::default()
        };
        let mut visible = Vec::new();
        push_build_volume(&mut visible, [40.0, 30.0], 50.0, &settings);
        let grid_color = linear_color(settings.grid_color);
        let grid_vertices = visible
            .iter()
            .filter(|vertex| vertex.color == grid_color)
            .count();
        assert!(grid_vertices > 0);
        assert!(visible[..6]
            .iter()
            .all(|vertex| vertex.color == linear_color(settings.platform_color)));

        settings.show_grid = false;
        let mut hidden = Vec::new();
        push_build_volume(&mut hidden, [40.0, 30.0], 50.0, &settings);
        assert!(!hidden.iter().any(|vertex| vertex.color == grid_color));
        assert!(hidden.len() < visible.len());

        settings.show_grid = true;
        settings.grid_spacing_mm = 20.0;
        let mut wider = Vec::new();
        push_build_volume(&mut wider, [40.0, 30.0], 50.0, &settings);
        let wider_grid_vertices = wider
            .iter()
            .filter(|vertex| vertex.color == grid_color)
            .count();
        assert!(wider_grid_vertices < grid_vertices);
    }

    #[test]
    fn model_vertices_use_custom_color_and_collision_highlight() {
        let mesh = Arc::new(lumislice_slice::Mesh {
            tris: vec![[[40.0, 40.0, 0.0], [60.0, 40.0, 0.0], [50.0, 60.0, 10.0]]],
        });
        let model = SceneModel {
            id: 3,
            name: "Triangle".into(),
            source: None,
            label_base_mesh: Arc::clone(&mesh),
            preparation_base_mesh: Arc::clone(&mesh),
            hollowing_recipe: None,
            mesh,
            labels: Vec::new(),
            transform: Transform::default(),
            supports: Vec::new(),
            support_regions: Vec::new(),
            hidden: false,
            stack_spacer: false,
        };
        let models = [model];
        let camera = Camera::new([100.0, 80.0], 100.0, &models, Orbit::default(), 1.0);
        let settings = ViewSettings {
            model_color: [10, 20, 30],
            ..ViewSettings::default()
        };
        let collisions = CollisionHighlightMap::new();
        let vertices = build_vertices(
            [100.0, 80.0],
            100.0,
            &models,
            &[],
            None,
            &[],
            &HighlightMap::new(),
            &collisions,
            None,
            &settings,
            &camera,
            false,
            None,
            SupportProfile::default(),
            [0.0; 8],
            &HashMap::new(),
        );
        assert_eq!(vertices.last().unwrap().color, linear_color([10, 20, 30]));

        let collisions = CollisionHighlightMap::from([(3, vec![true])]);
        let vertices = build_vertices(
            [100.0, 80.0],
            100.0,
            &models,
            &[],
            None,
            &[],
            &HighlightMap::new(),
            &collisions,
            None,
            &settings,
            &camera,
            false,
            None,
            SupportProfile::default(),
            [0.0; 8],
            &HashMap::new(),
        );
        assert_eq!(vertices.last().unwrap().color, [1.0, 0.12, 0.48, 1.0]);

        let heatmap = ThicknessHeatMap {
            model_id: 3,
            threshold_mm: 1.0,
            maximum_mm: 2.0,
            face_thickness_mm: vec![Some([0.0, 1.0, 2.0])],
        };
        let collisions = CollisionHighlightMap::new();
        let vertices = build_vertices(
            [100.0, 80.0],
            100.0,
            &models,
            &[],
            None,
            &[],
            &HighlightMap::new(),
            &collisions,
            Some(&heatmap),
            &settings,
            &camera,
            false,
            None,
            SupportProfile::default(),
            [0.0; 8],
            &HashMap::new(),
        );
        let model_colors = &vertices[vertices.len() - 3..];
        assert_eq!(model_colors[0].color, thickness_color(0.0, 1.0, 2.0));
        assert_eq!(model_colors[1].color, thickness_color(1.0, 1.0, 2.0));
        assert_eq!(model_colors[2].color, thickness_color(2.0, 1.0, 2.0));
        assert_ne!(model_colors[0].color, model_colors[1].color);
        assert_ne!(model_colors[1].color, model_colors[2].color);
    }

    #[test]
    fn section_caps_follow_flip_and_are_cached_until_the_plane_changes() {
        let mesh = crate::mesh_io::load_model(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/cube.stl")
                .as_path(),
        )
        .unwrap();
        let mut scene = Scene::default();
        let id = scene.add_model("Cube".into(), None, Arc::new(mesh), [100.0, 100.0]);
        let mut section = ClippingPlane {
            enabled: true,
            axis: SectionAxis::Z,
            position_mm: 5.0,
            ..ClippingPlane::default()
        };
        let area = |caps: &Vec<[[f32; 3]; 3]>| {
            caps.iter()
                .map(|triangle| {
                    let normal =
                        cross(sub(triangle[1], triangle[0]), sub(triangle[2], triangle[0]));
                    dot(normal, normal).sqrt() * 0.5
                })
                .sum::<f32>()
        };
        assert!((area(&section.caps_for_models(scene.models())[&id]) - 100.0).abs() < 0.001);
        let cached = section.caps_for_models(scene.models())[&id].as_ptr();
        assert_eq!(
            cached,
            section.caps_for_models(scene.models())[&id].as_ptr()
        );
        section.flipped = true;
        assert!((area(&section.caps_for_models(scene.models())[&id]) - 100.0).abs() < 0.001);
        let (normal, offset) = section.normal_offset();
        assert_eq!(normal, [0.0, 0.0, -1.0]);
        assert_eq!(offset, -5.0);
        section.position_mm = 20.0;
        assert!(section.caps_for_models(scene.models())[&id].is_empty());
    }

    #[test]
    fn lighting_uniform_is_normalized_and_invalid_settings_are_sanitized() {
        let settings = ViewSettings {
            light_direction: [0.0, 3.0, 4.0],
            light_intensity: 0.75,
            ..ViewSettings::default()
        };
        let uniform = lighting_uniform(&settings);
        assert!((uniform[1] - 0.6).abs() < 0.0001);
        assert!((uniform[2] - 0.8).abs() < 0.0001);
        assert_eq!(uniform[3], 0.75);

        let invalid = ViewSettings {
            grid_spacing_mm: f32::NAN,
            light_direction: [0.0; 3],
            light_intensity: f32::INFINITY,
            ..ViewSettings::default()
        }
        .sanitized();
        assert_eq!(invalid.grid_spacing_mm, 10.0);
        assert_eq!(
            invalid.light_direction,
            ViewSettings::default().light_direction
        );
        assert_eq!(invalid.light_intensity, 1.0);
    }

    #[test]
    fn gizmo_axes_use_standard_semitransparent_colors() {
        let colors = [axis_color(0), axis_color(1), axis_color(2)];
        assert!(colors[0].r() > colors[0].g() && colors[0].r() > colors[0].b());
        assert!(colors[1].g() > colors[1].r() && colors[1].g() > colors[1].b());
        assert!(colors[2].b() > colors[2].r() && colors[2].b() > colors[2].g());
        assert!(colors.iter().all(|color| color.a() < u8::MAX));
    }
}
