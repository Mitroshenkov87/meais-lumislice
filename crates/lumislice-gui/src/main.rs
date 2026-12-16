#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use eframe::egui;
use lumislice_gui::{app, branding, headless, logging, sidecar, startup, theme};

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
    let agent = startup::agent_options(args.clone()).unwrap_or_else(|error| {
        eprintln!("Lumislice: {error}");
        std::process::exit(2);
    });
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
        &format!("MEAIS Lumislice {}", branding::display_version()),
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            match app::LumisliceApp::new(
                cc,
                initial_model,
                agent.endpoint.map(|endpoint| (endpoint, agent.read_only)),
            ) {
                Ok(app) => Ok(Box::new(app)),
                Err(error) => {
                    Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error).into())
                }
            }
        }),
    )
}
