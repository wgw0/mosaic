#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod clean;
mod cleanup;
mod kinds;
mod list;
mod loaded;
mod map;
mod recycling;
mod scan;
mod security;
mod selection;
mod system;
mod task;
#[cfg(test)]
mod testing;
mod threats;
mod titlebar;
mod treemap;

use eframe::egui;

fn main() -> eframe::Result {
    // Deep folder trees recurse, so give the scanning threads a roomy stack.
    rayon::ThreadPoolBuilder::new()
        .stack_size(16 << 20)
        .build_global()
        .expect("thread pool");

    // Optional argument: a folder to scan, or --cleanup or --security to open on that screen.
    let start = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 560.0])
            .with_decorations(false)
            .with_icon(egui::IconData {
                rgba: include_bytes!("../assets/icon.rgba").to_vec(),
                width: 256,
                height: 256,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "Mosaic",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, start)))),
    )
}
