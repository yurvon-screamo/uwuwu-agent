#![cfg_attr(
    target_arch = "wasm32",
    deny(clippy::disallowed_types, clippy::disallowed_methods)
)]

pub mod api;
pub mod app;
pub mod app_board;
pub mod app_devices;
pub mod app_public;
pub mod app_public_view;
pub mod app_screens;
pub mod app_secrets;
pub mod app_secrets_modals;
pub mod app_secrets_rows;
/// Debug-сиды экранов: только тестовый контур (фича `test-support`),
/// в wasm-бандл модуль не компилируется.
#[cfg(feature = "test-support")]
pub mod app_seeds;
pub mod app_topbar;
pub mod app_views;
pub mod app_wiki;
pub mod app_wiki_edit;
pub mod app_wiki_handlers;
pub mod app_wiki_modals;
pub mod app_wiki_tree;
pub mod app_wiki_tree_rows;
pub mod app_wiki_view;
pub mod attach;
pub mod backdrop;
pub mod board_sort;
pub mod button;
pub mod card;
pub mod card_action;
pub mod card_reason;
pub mod comments;
pub mod connections_view;
pub mod doc_browser;
pub mod empty;
pub mod fields;
pub mod icons;
pub mod list_screen;
pub mod load;
pub mod modals;
pub mod modals_cron;
pub mod modals_new_task;
pub mod page;
pub mod page_frame;
pub mod project_card_parts;
pub mod public;
pub mod soft_breaks;
pub mod theme;
#[cfg(target_arch = "wasm32")]
pub mod web_transport;
pub mod widgets;
pub mod wiki;
pub mod wiki_links;

/// Веб-точка входа (#2362): сервер раздаёт эту сборку с корня, API —
/// same-origin, кука oc_gate едет сама (гейт сервера #2318).
#[cfg(target_arch = "wasm32")]
mod web {
    use crate::{api, app};
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    pub struct WebHandle {
        runner: eframe::WebRunner,
    }

    #[wasm_bindgen]
    impl WebHandle {
        #[wasm_bindgen(constructor)]
        pub fn new() -> Self {
            eframe::WebLogger::init(log::LevelFilter::Info).ok();
            Self {
                runner: eframe::WebRunner::new(),
            }
        }

        #[wasm_bindgen]
        pub async fn start(&self, canvas: web_sys::HtmlCanvasElement) -> Result<(), JsValue> {
            let (tx, rx) = std::sync::mpsc::channel();
            let origin = web_sys::window()
                .and_then(|w| w.location().origin().ok())
                .unwrap_or_else(|| "http://127.0.0.1:8090".into());
            let api = api::Api::new(origin);
            // Glow, не Wgpu: на Wgpu веб-канвас мажет кадры (прецедент
            // «Фоилкапа» — та же поломка чинилась сменой GPU-рендера).
            let options = eframe::WebOptions {
                renderer: eframe::Renderer::Glow,
                ..Default::default()
            };
            self.runner
                .start(
                    canvas,
                    options,
                    Box::new(move |cc| Ok(Box::new(app::App::new(api, tx, rx, cc)))),
                )
                .await
        }

        #[wasm_bindgen]
        pub fn destroy(&self) {
            self.runner.destroy();
        }

        #[wasm_bindgen]
        pub fn has_panicked(&self) -> bool {
            self.runner.has_panicked()
        }

        #[wasm_bindgen]
        pub fn panic_message(&self) -> Option<String> {
            self.runner.panic_summary().map(|s| s.message())
        }
    }
}
