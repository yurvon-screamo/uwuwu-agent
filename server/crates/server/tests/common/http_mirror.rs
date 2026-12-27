//! Зеркала соседних модулей `api/http.rs` для PG-харнессов, включающих
//! файл роутера по пути (`wiki_route_pg`, `ready_pool_exhaustion_tcp`):
//! один экземпляр вместо дублей в каждом тестовом бинаре (#2446 Low).
//! Включается как `mod mirror`, публичные имена алиасятся в корень
//! тестового бинаря — `super::ui` и прочие у `http_api` резолвятся там же.

pub mod ui {
    pub struct UiState {}
    pub fn router(
        _state: std::sync::Arc<super::super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::super::http_api::AppState>> {
        axum::Router::new()
    }
}

pub mod web_ui {
    pub fn router(
        _state: std::sync::Arc<super::super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::super::http_api::AppState>> {
        axum::Router::new()
    }
}

pub mod ui_attachments {
    pub async fn serve_attachment() -> axum::response::Response {
        axum::http::StatusCode::NOT_FOUND.into_response()
    }
    use axum::response::IntoResponse as _;
}

pub mod oauth {
    pub type FileClientStore = oauth_as::store::MemoryStorage;
    pub fn admin_router(
        _state: std::sync::Arc<super::super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::super::http_api::AppState>> {
        axum::Router::new()
    }
    pub struct IpLimiter {}
    impl IpLimiter {
        pub fn new<T>(_limit: u32, _window_ms: u64, _clock: std::sync::Arc<T>) -> Self {
            Self {}
        }
    }
    pub mod support {
        pub struct FakeClock {}
        impl FakeClock {
            pub fn new(_start_ms: u64) -> Self {
                Self {}
            }
        }
    }
}

pub mod login {
    pub fn router(
        _state: std::sync::Arc<super::super::http_api::AppState>,
    ) -> axum::Router<std::sync::Arc<super::super::http_api::AppState>> {
        axum::Router::new()
    }
}

pub mod public_docs {
    pub fn router() -> axum::Router<std::sync::Arc<super::super::http_api::AppState>> {
        axum::Router::new()
    }
}

pub mod public_queue {
    pub fn router() -> axum::Router<std::sync::Arc<super::super::http_api::AppState>> {
        axum::Router::new()
    }
}
