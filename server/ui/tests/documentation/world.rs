//! Мир cucumber-контура: харнесс веб-UI живёт в World и переживает
//! шаги сценария (образец foilcap: cucumber 0.23 не требует Send/Sync).

use crate::common::{UiTest, DESKTOP};

#[derive(cucumber::World)]
pub struct UiWorld {
    pub ui: Option<UiTest>,
    pub viewport: egui::Vec2,
}

impl Default for UiWorld {
    fn default() -> Self {
        Self {
            ui: None,
            viewport: DESKTOP,
        }
    }
}

impl std::fmt::Debug for UiWorld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiWorld")
            .field("has_ui", &self.ui.is_some())
            .field("viewport", &self.viewport)
            .finish()
    }
}

impl UiWorld {
    pub fn build(&mut self, seed: impl FnOnce(&mut uwuwu_ui::app::App)) {
        let mut ui = UiTest::new(self.viewport);
        ui.seed(seed);
        self.ui = Some(ui);
    }

    pub fn ui(&mut self) -> &mut UiTest {
        self.ui.as_mut().expect("Given-шаг должен собрать харнесс")
    }
}
