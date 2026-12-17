use crate::scene::ModelId;

#[derive(Debug)]
pub struct GeometryState {
    pub operand: Option<ModelId>,
    pub plane_point: [f32; 3],
    pub plane_normal: [f32; 3],
    pub coating_thickness: f32,
    pub sharp_angle: f32,
    pub wrap_resolution: u32,
    pub shells: Vec<lumislice_mesh_ops::MeshShell>,
    pub selected_shell: usize,
    pub repair_report: Option<lumislice_mesh_ops::AdvancedRepairReport>,
    pub sharp_triangles: Vec<lumislice_mesh_ops::SharpTriangle>,
    pub cut_keep_both: bool,
    pub connectors_enabled: bool,
    pub connector_options: lumislice_mesh_ops::ConnectorOptions,
}

impl Default for GeometryState {
    fn default() -> Self {
        Self {
            operand: None,
            plane_point: [0.0, 0.0, 5.0],
            plane_normal: [0.0, 0.0, 1.0],
            coating_thickness: 0.2,
            sharp_angle: 2.0,
            wrap_resolution: 64,
            shells: Vec::new(),
            selected_shell: 0,
            repair_report: None,
            sharp_triangles: Vec::new(),
            cut_keep_both: true,
            connectors_enabled: false,
            connector_options: lumislice_mesh_ops::ConnectorOptions::default(),
        }
    }
}

impl GeometryState {
    pub fn clear_results(&mut self) {
        self.shells.clear();
        self.selected_shell = 0;
        self.sharp_triangles.clear();
    }
}
