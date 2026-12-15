#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod analysis;
mod app;
mod branding;
mod custom_printer;
mod custom_resin;
mod engine;
mod generation;
mod headless;
mod i18n;
mod icons;
mod layer_preview;
mod layout;
mod logging;
mod mesh_io;
mod mini_view;
mod models;
mod orient;
mod print_settings;
mod project;
mod recent;
mod scene;
mod sidecar;
mod startup;
#[allow(dead_code)]
mod text_generation;
mod theme;
mod tools;
mod viewport;

use eframe::egui;

fn main() -> eframe::Result {
    logging::init();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(result) = sidecar::write_report_if_requested(&args) {
        if let Err(error) = result {
            eprintln!("Lumislice: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if headless::is_headless(&args) {
        let config = headless::parse_args(args).unwrap_or_else(|error| {
            eprintln!("Lumislice: {error}");
            std::process::exit(2);
        });
        match headless::run(&config) {
            Ok(report) => headless::print_report(&report),
            Err(error) => {
                eprintln!("Lumislice: {error}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    let initial_model = startup::initial_model(args, std::env::var_os("LUMISLICE_OPEN"))
        .unwrap_or_else(|error| {
            eprintln!("Lumislice: {error}");
            std::process::exit(2);
        });
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([1100.0, 700.0]);
    let viewport = match branding::window_icon() {
        Some(icon) => viewport.with_icon(icon),
        None => viewport,
    };
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        &format!("Lumislice {}", branding::display_version()),
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            match app::LumisliceApp::new(cc, initial_model) {
                Ok(app) => Ok(Box::new(app)),
                Err(error) => {
                    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error).into())
                }
            }
        }),
    )
}
