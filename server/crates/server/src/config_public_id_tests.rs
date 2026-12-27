//! Старт-валидация `[[project]].public_id` (uwuwu#3250): непрозрачный ID
//! публичного эндпоинта очереди — формат, уникальность, не имя проекта.

#[cfg(test)]
mod tests {
    use crate::config::tests::{committed_config, load_text};

    fn find_project(src: &str, name: &str) -> usize {
        let marker = format!("[[project]]\nname = \"{name}\"\n");
        src.find(&marker)
            .unwrap_or_else(|| panic!("проект {name} в носителе"))
            + marker.len()
    }

    /// Носитель без единого `public_id`: живой конфиг несёт их с #946,
    /// а тесты вставляют свои значения — без снятия дублей TOML падает
    /// раньше валидации (#2665: мастер-красный пин, тесты чинят фикстуру).
    fn without_public_id(src: &str) -> String {
        src.lines()
            .filter(|l| !l.trim_start().starts_with("public_id"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Вставка `public_id` в проект `name` без снятия существующих
    /// (для теста дубля: две вставки одного id в stripped-носитель).
    fn insert_public_id(src: &str, name: &str, id: &str) -> String {
        let at = find_project(src, name);
        let mut src = src.to_string();
        src.insert_str(at, &format!("public_id = \"{id}\"\n"));
        src
    }

    /// Проект `name` в носителе получает ключ `public_id = <id>`
    /// (носитель предварительно stripped от живых id).
    fn with_public_id(src: &str, name: &str, id: &str) -> String {
        insert_public_id(&without_public_id(src), name, id)
    }

    fn rejected(src: &str) -> String {
        load_text(src)
            .expect_err("невалидный public_id отклоняет загрузку")
            .to_string()
    }

    /// Валидный ID грузится; дубль в другом проекте — отказ с именем проекта.
    #[test]
    fn public_id_duplicate_is_rejected_with_project_name() {
        load_text(&with_public_id(
            &committed_config(),
            "uwuwu",
            "qwertyuiopasdfghjk",
        ))
        .expect("уникальный ID грузится");
        let base = without_public_id(&committed_config());
        let twice = insert_public_id(
            &insert_public_id(&base, "uwuwu", "qwertyuiopasdfghjk"),
            "origa",
            "qwertyuiopasdfghjk",
        );
        let err = rejected(&twice);
        assert!(
            err.contains("public_id повторяется") && err.contains("origa"),
            "{err}"
        );
    }

    /// Формат `[A-Za-z0-9_-]{16,64}`: короткий и с посторонним символом — отказ.
    #[test]
    fn public_id_bad_shape_is_rejected() {
        for bad in ["short_123", "has spaces and long enough"] {
            let err = rejected(&with_public_id(&committed_config(), "uwuwu", bad));
            assert!(err.contains("формат"), "{bad}: {err}");
        }
    }

    /// ID, равный имени проекта, раскрывал бы имя в публичном API — отказ.
    #[test]
    fn public_id_equal_to_project_name_is_rejected() {
        let mut src = committed_config();
        src.push_str(
            "\n[[project]]\nname = \"selfnamedproject00001\"\n\
             public_id = \"selfnamedproject00001\"\n",
        );
        let err = rejected(&src);
        assert!(err.contains("равен имени проекта"), "{err}");
    }

    /// Ключ отсутствует — старт обычный (эндпоинт проекта ответит 404).
    #[test]
    fn public_id_is_optional() {
        let cfg = load_text(&without_public_id(&committed_config())).expect("носитель грузится");
        assert!(cfg.project.iter().all(|p| p.public_id.is_none()));
    }
}
