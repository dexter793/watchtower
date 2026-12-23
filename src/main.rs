// No console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod config;
mod dialog;
#[cfg(test)]
mod e2e;
mod events;
mod live;
mod motion;
mod net;
mod onvif;
mod pages;
mod player;
mod proc;
mod recorder;
mod recordings;
mod stream;
mod theme;
mod update;

fn main() -> eframe::Result {
    update::mark_running();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("WatchTower")
        .with_app_id("WatchTower")
        .with_icon(icon)
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([900.0, 600.0]);
    // For automated screenshots: WATCHTOWER_POS=x,y places the window.
    if let Some((x, y)) = std::env::var("WATCHTOWER_POS").ok().and_then(|v| {
        let (a, b) = v.split_once(',')?;
        Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?))
    }) {
        viewport = viewport.with_position([x, y]).with_active(false);
    }
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    save_memory(&mut options);
    eframe::run_native("WatchTower", options, Box::new(|cc| Ok(Box::new(app::App::new(cc.egui_ctx.clone())))))
}

/// Video needs little from the graphics card, so prefer small memory pools and the low-power card.
fn save_memory(options: &mut eframe::NativeOptions) {
    use eframe::{egui_wgpu::WgpuSetup, wgpu};
    if let WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.power_preference = wgpu::PowerPreference::LowPower;
        if cfg!(windows) {
            // One graphics system instead of three; OpenGL stays as the fallback for old cards.
            setup.instance_descriptor.backends = wgpu::Backends::DX12 | wgpu::Backends::GL;
        }
        let base = setup.device_descriptor.clone();
        setup.device_descriptor =
            std::sync::Arc::new(move |adapter| wgpu::DeviceDescriptor { memory_hints: wgpu::MemoryHints::MemoryUsage, ..base(adapter) });
    }
}
