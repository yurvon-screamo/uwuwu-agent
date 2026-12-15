//! Единое состояние чтения экрана (аудит лэйаута, P0-4): шесть
//! одинаковых enum (ProjectsLoad, DevicesLoad, ConnectionsLoad,
//! SecretsLoad в app.rs, WikiLoad, PublicLoad) и ручной диспетчер
//! ошибок по экранам заменены одним типом. `Done` несёт данные: пока
//! список не прочитан, его физически нет — пустое состояние не
//! вспыхивает при загрузке и при сбое.

/// Грузится, прочитан (`Done` с данными) или сбой (текст ошибки — его
/// рисует баннер под шапкой приложения, тело экрана остаётся пустым).
#[derive(Clone, Default, PartialEq)]
pub(crate) enum Load<T> {
    #[default]
    Loading,
    Done(T),
    Failed(String),
}

impl<T> Load<T> {
    /// Данные — только прочитанные.
    pub(crate) fn get(&self) -> Option<&T> {
        match self {
            Self::Done(data) => Some(data),
            _ => None,
        }
    }

    /// Копия данных (`T: Clone`); не прочитаны — пусто.
    pub(crate) fn cloned(&self) -> Option<T>
    where
        T: Clone,
    {
        match self {
            Self::Done(data) => Some(data.clone()),
            _ => None,
        }
    }

    /// Текст сбоя.
    pub(crate) fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(e) => Some(e),
            _ => None,
        }
    }

    pub(crate) fn is_done(&self) -> bool {
        matches!(self, Self::Done(_))
    }

    pub(crate) fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }
}

#[cfg(test)]
mod tests {
    use super::Load;

    /// Данные существуют только в `Done`: загрузка и сбой не подсовывают
    /// пустой список под пустое состояние экрана.
    #[test]
    fn data_exists_only_when_done() {
        let loading: Load<Vec<u8>> = Load::default();
        assert!(loading.is_loading());
        assert_eq!(loading.get(), None);
        assert_eq!(loading.cloned(), None);
        assert_eq!(loading.error(), None);

        let done = Load::Done(vec![1, 2]);
        assert!(done.is_done());
        assert_eq!(done.cloned(), Some(vec![1, 2]));

        let failed = Load::<Vec<u8>>::Failed("HTTP 503".into());
        assert_eq!(failed.error(), Some("HTTP 503"));
        assert_eq!(failed.cloned(), None);
    }
}
