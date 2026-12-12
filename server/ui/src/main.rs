#[cfg(not(target_arch = "wasm32"))]
use uwuwu_ui::{api, app};

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result<()> {
    let base = std::env::var("UWUWU_UI_URL").unwrap_or_else(|_| "http://127.0.0.1:8090".into());
    let token = std::env::var("UWUWU_UI_TOKEN").unwrap_or_default();
    let (tx, rx) = std::sync::mpsc::channel();
    let api = api::Api::new(base, token);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_title("uwuwu"),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "uwuwu",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(api, tx, rx, cc)))),
    )
}

/// Wasm-сборка бинарем не запускается: точка входа — WebHandle в lib.rs.
#[cfg(target_arch = "wasm32")]
fn main() {}
