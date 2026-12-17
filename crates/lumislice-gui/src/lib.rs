pub mod agent_ipc;
pub mod analysis;
pub mod app;
pub mod branding;
pub mod collision;
pub mod generation;
pub mod geometry;
pub mod i18n;
pub mod icons;
pub mod layer_preview;
pub mod layer_tools;
pub mod layout;
pub mod logging;
pub mod measurement;
pub mod mini_view;
pub mod model_tools;
pub mod models;
pub mod recent;
pub mod shortcuts;
pub mod sidecar;
pub mod startup;
pub mod support_mesh;
pub mod support_presets;
#[allow(dead_code)]
pub mod text_generation;
pub mod theme;
pub mod tools;
pub mod viewport;

pub use lumislice_workflow::{
    calibration, custom_printer, custom_resin, engine, headless, image_labels, labels,
    layer_analysis, layer_io, mesh_io, model_export, network, orient, output, packing, platform,
    print_settings, printer_mask, project, scene, support_regions,
};

#[cfg(test)]
mod engine_view_tests {
    use crate::engine::slice_models;
    use crate::print_settings::PrintSettings;
    use crate::scene::Scene;
    use crate::viewport::ViewGeometry;
    use lumislice_core::PrinterDatabase;
    use lumislice_slice::Mesh;
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn view_geometry_and_sliced_output_share_xyz_and_resolution() {
        let mut printer = PrinterDatabase::built_in()
            .unwrap()
            .get("elegoo-mars-3-pro")
            .unwrap()
            .clone();
        printer.resolution_x = 64;
        printer.resolution_y = 64;
        printer.display_mm_x = 30.0;
        printer.display_mm_y = 30.0;
        printer.build_height_mm = 20.0;
        let machine = printer.machine_profile();
        let view = ViewGeometry::from(&machine);
        let settings = PrintSettings::from_profiles(&printer, None);
        let mesh: Arc<Mesh> = Arc::new(
            lumislice_slice::stl::load_stl(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/cube.stl"),
            )
            .unwrap(),
        );
        let mut scene = Scene::default();
        scene.add_model("Cube".into(), None, mesh, machine.display_mm.into());
        let job = slice_models(scene.models(), &machine, &settings).unwrap();

        assert_eq!(view.plate, [job.display_mm.0, job.display_mm.1]);
        assert_eq!(view.build_height_mm, job.machine_z_mm);
        assert_eq!(view.resolution, job.resolution);
        assert!(job
            .layers
            .iter()
            .all(|layer| (layer.image.width, layer.image.height) == view.resolution));
    }
}
