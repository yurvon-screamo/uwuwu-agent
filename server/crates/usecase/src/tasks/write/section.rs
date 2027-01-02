use super::*;

struct SectionRead<'a> {
    section: &'a str,
    content: &'a str,
    confirm: bool,
    current: crate::ports::IssueView,
}

struct SectionPrepared {
    next: String,
    edit: md_section::SectionEdit,
    body_was: usize,
    section_was: usize,
    section_now: usize,
    confirmed: bool,
    leading_headings_stripped: usize,
    explicit_clear: bool,
}

impl TaskWriteUseCase {
    pub(super) async fn set_body_section_impl(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'_>,
    ) -> UsecaseResult<SectionEditReport> {
        let p = self.section_prepare(project, number, write).await?;
        let receipt = self.set_body_impl(project, number, Some(&p.next)).await?;
        let (action, duplicates_removed) = match p.edit {
            md_section::SectionEdit::Replaced {
                duplicates_removed, ..
            } => (SectionAction::Replaced, duplicates_removed),
            md_section::SectionEdit::Appended => (SectionAction::Appended, 0),
        };
        Ok(SectionEditReport {
            cleared: action == SectionAction::Replaced && p.explicit_clear,
            action,
            duplicates_removed,
            leading_headings_stripped: p.leading_headings_stripped,
            body_was: p.body_was,
            body_size: receipt.body_size,
            section_was: p.section_was,
            section_now: p.section_now,
            confirmed: p.confirmed,
            body_hash: receipt.body_hash,
            verified: receipt.verified,
        })
    }

    async fn section_prepare(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'_>,
    ) -> UsecaseResult<SectionPrepared> {
        let read = self.section_read(project, number, write).await?;
        self.section_build(number, read)
    }

    async fn section_read<'a>(
        &self,
        project: &str,
        number: u64,
        write: SectionWrite<'a>,
    ) -> UsecaseResult<SectionRead<'a>> {
        let SectionWrite {
            section,
            content,
            base_hash,
            confirm,
        } = write;
        if section.trim().is_empty() {
            return Err(UsecaseError::Board(
                "the section is empty — provide the heading".into(),
            ));
        }
        if base_hash.trim().is_empty() {
            return Err(UsecaseError::Board(
                "base_hash is required (body_hash from the fm of task_get)".into(),
            ));
        }
        let board = self.board_of(project);
        if board.is_empty() {
            return Err(UsecaseError::Board(format!(
                "project «{project}» is not in the config"
            )));
        }
        let current = self.board.read_issue(&board, number).await?;
        let actual = md_section::body_hash(&current.body);
        if actual != base_hash {
            return Err(UsecaseError::Board(format!(
                "body of #{number} changed since the read (stale base_hash); \
                 current body_hash: {actual} — re-read task_get and retry"
            )));
        }
        // Гард пустой записи (#1572, сценарий 3): content отсутствует —
        // громкий отказ с мерой текущей секции и рецептом; тихая деградация
        // до очистки стирала секции под квитанции «cleared» (кластеры
        // 23–24.11: find/replace молча strip'нулись).
        let Some(content) = content else {
            let now = match md_section::section_content_len(&current.body, section) {
                Some(was) => format!(
                    "section «{section}» carries {was} bytes now (namesake duplicates \
                     included in the measure)"
                ),
                None => format!("section «{section}» is not in the body"),
            };
            return Err(UsecaseError::Board(format!(
                "section «{section}» of #{number}: write refused — the `content` parameter is \
                 absent or not a string; task_body_section REPLACES the section content \
                 (write, not read; {now}). Read via task_get; to clear deliberately pass \
                 content: \"\""
            )));
        };
        Ok(SectionRead {
            section,
            content,
            confirm,
            current,
        })
    }

    fn section_build(&self, number: u64, read: SectionRead<'_>) -> UsecaseResult<SectionPrepared> {
        let SectionRead {
            section,
            content,
            confirm,
            current,
        } = read;
        // Ведущая копия заголовка в content — штатный срез из task_get:
        // снимается до записи, счётчик идёт в квитанцию отдельно от дублей
        // старого тела (фасттрек #2157). Чужой ведущий заголовок — отказ
        // ещё до записи; эффективный контент — мера «стало» в квитанции.
        let (content, leading_headings_stripped) =
            md_section::strip_leading_section_heading(content, section)
                .map_err(UsecaseError::Board)?;
        // Ведущие копии уже сняты выше, счётчик живёт в квитанции; подготовленный
        // путь не снимает их второй раз — правило снятия работает в одной точке.
        let (next, edit) = md_section::replace_md_section_prepared(&current.body, section, content)
            .map_err(UsecaseError::Board)?;
        // Гард радикального сжатия (#1409-класс, #1572 срез 3): секционная
        // дельта не срезает треть носителя / большую секцию; ошибочный
        // короткий контент стирал отчёты (инстанс #1277, 19.11: 19К → 1).
        // Явная очистка (пустой/whitespace content) — осознанный акт, гард
        // не трогает (рецепт отказа полного task_body на неё опирается);
        // append растит тело — мера секции 0, оба плеча молчат.
        let body_was = current.body.len();
        let explicit_clear = content.trim().is_empty();
        let section_was = match edit {
            md_section::SectionEdit::Replaced {
                old_content_len, ..
            } => old_content_len,
            md_section::SectionEdit::Appended => 0,
        };
        // «стало» — той же мерой, что «было» (байты строк без переводов,
        // ревью #1572 Low): числа квитанции сопоставимы
        let section_now = md_section::section_content_metric(content);
        let confirmed = if explicit_clear {
            false
        } else {
            shrink_guard(
                section,
                number,
                ShrinkMeasures {
                    body_was,
                    body_now: next.len(),
                    section_was,
                    section_now,
                    confirm,
                },
            )?
        };
        // Потеря записей требований секционной правкой (#3112): судится и
        // для явной очистки — пустая «Постановка» сносит таблицу так же.
        records_lost_guard(number, &current.body, &next, confirm)?;
        Ok(SectionPrepared {
            next,
            edit,
            body_was,
            section_was,
            section_now,
            confirmed,
            leading_headings_stripped,
            explicit_clear,
        })
    }
}
