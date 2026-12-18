//! Пин ветки таймаута листинга журнала в boot-pass поверхности MCP
//! (#2658, Low тест-ревью): мёртвый, но маршрутизируемый serve не должен
//! держать boot дольше дедлайна — листинг внутри того же 60-секундного
//! окна, локации доберёт префлайт при спавне. Виртуальное время
//! (start_paused): сторожем служит сам timeout boot-pass — первым
//! срабатывает только на регрессии «таймаут листинга снят».

use super::mcp_surface_boot_pass;
use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uwuwu_usecase::{
    AgentSessionGateway, AssistantReply, Liveness, SessionInfo, SessionSpec, UsecaseResult,
};

struct HangListGateway {
    refreshed: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl AgentSessionGateway for HangListGateway {
    async fn create_session(&self, _s: &SessionSpec) -> UsecaseResult<String> {
        Ok("ses_fake".into())
    }
    async fn prompt(&self, _s: &str, _t: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn run_command(&self, _s: &str, _n: &str, _a: &str, _b: u64) -> UsecaseResult<()> {
        Ok(())
    }
    async fn delete_session(&self, _s: &str) -> UsecaseResult<()> {
        Ok(())
    }
    async fn liveness(&self, _s: &str) -> Liveness {
        Liveness::Alive
    }
    async fn last_activity_ms(&self, _s: &str) -> UsecaseResult<Option<u64>> {
        Ok(None)
    }
    async fn last_assistant_reply(&self, _s: &str) -> UsecaseResult<Option<AssistantReply>> {
        Ok(None)
    }
    async fn list_sessions(&self) -> UsecaseResult<Vec<SessionInfo>> {
        // Листинг висит дольше любого дедлайна boot-pass (60 с): на снятии
        // таймаута виртуальное время дойдёт сюда и вернёт сессию — refresh
        // её локации вызовется, и пин покраснеет.
        tokio::time::sleep(Duration::from_secs(3600)).await;
        Ok(vec![SessionInfo {
            id: "ses-hang".into(),
            title: "probe".into(),
            agent: "tester".into(),
            directory: "/hang-listing".into(),
            updated_ms: 0,
            parent_id: None,
            outcome: String::new(),
            total_tokens: 0,
            busy: false,
        }])
    }
    async fn export_session(&self, _s: &str) -> UsecaseResult<String> {
        Ok(String::new())
    }
    async fn mcp_surface_refresh(
        &self,
        directory: &str,
    ) -> UsecaseResult<uwuwu_usecase::McpSurfaceOutcome> {
        self.refreshed
            .lock()
            .expect("refreshed lock")
            .push(directory.to_string());
        Ok(uwuwu_usecase::McpSurfaceOutcome::Transitioned)
    }
}

#[tokio::test(start_paused = true)]
async fn boot_pass_listing_timeout_skips_refresh_without_hanging_boot() {
    let refreshed = Arc::new(Mutex::new(Vec::new()));
    let gateway: uwuwu_usecase::Gateway = Arc::new(HangListGateway {
        refreshed: refreshed.clone(),
    });
    let router = uwuwu_usecase::SessionRouter::new("fake-exec", gateway, vec![], HashMap::new());
    // Под паузой виртуальное время идёт к ближнему таймеру: timeout
    // boot-pass (60 с) против сна листинга (3600 с) — boot возвращается
    // по таймауту листинга, не дождавшись списка.
    let clock: Arc<dyn uwuwu_usecase::Clock> = Arc::new(crate::clock::SystemClock);
    let store = crate::state::StateStore::load(
        std::env::temp_dir().join(format!("uwuwu-boot-listing-{}", std::process::id())),
        clock,
    );
    let store: Arc<dyn uwuwu_usecase::McpSurfaceStore> = Arc::new(store);
    mcp_surface_boot_pass(&router, &store).await;
    assert!(
        refreshed.lock().expect("refreshed lock").is_empty(),
        "листинг не уложился в дедлайн — refresh локаций не вызван, boot не завис"
    );
}
