use super::*;

impl TaskWriteUseCase {
    /// Классы строки с носителя (#1357, #2163, #2608): direct гвардит
    /// ребро In Progress → Review и вход в Design/ReviewPlan, глубина —
    /// ReviewResult → UserReview, запрет тест-контура, Todo → In Progress
    /// и вход в дизайн-стадии. На этих рёбрах (и только на них) классы
    /// читаются свежим fields.load, на остальных — (false, Full).
    /// Отдельный метод: edit не несёт редкой читающей ветки
    /// (smell-гигиена дельты).
    pub(super) async fn carrier_classes(
        &self,
        number: u64,
        current: Status,
        to: Status,
    ) -> (
        bool,
        Depth,
        Option<std::collections::HashMap<String, String>>,
    ) {
        use Status as S;
        // Вход в дизайн-стадии гвардит direct/depth на любом исходящем
        // статусе, включая resume NA → Design/ReviewPlan (#2608 ревью):
        // без настоящих классов доменный запрет не срабатывает.
        let design_entry = current != to && matches!(to, S::Design | S::ReviewPlan);
        let relevant = design_entry
            || matches!(
                (current, to),
                (S::Todo, S::InProgress)
                    | (S::InProgress, S::UserReview)
                    | (S::ReviewResult, S::UserReview)
                    | (S::InProgress, S::Testing)
                    | (S::ReviewResult, S::Testing)
            );
        if !relevant {
            return (false, Depth::Full, None);
        }
        match self.fields.load(number).await {
            Ok(fields) => {
                let direct = fields
                    .get(naming::F_DIRECT)
                    .map(|v| v == "on")
                    .unwrap_or(false);
                // Глубина: правило чтения одно на все сайты
                // (`naming::depth_from_carrier`), тот же источник, что у тика.
                let depth = naming::depth_from_carrier(
                    fields.get(naming::F_DEPTH).map(String::as_str),
                    fields.get(naming::F_FACT_TRACK).map(String::as_str),
                    number,
                );
                // Карта полей возвращается гарду перехода в Review
                // (#2352): одно чтение на вызов вместо второго рида.
                (direct, depth, Some(fields))
            }
            // чтение полей упало — классы неизвестны: классовые рёбра
            // закрыты (консервативно), отказ громкий на следующем
            // гарде канона
            Err(e) => {
                tracing::warn!(
                    event = "board.class_flags_unreadable",
                    number,
                    error = %e,
                    "Классы строки не прочитаны — классовые рёбра закрыты"
                );
                (false, Depth::Full, None)
            }
        }
    }

    /// Предусловия патча до любой мутации: парность вердикта (#1837) и
    /// классовая пара строки (direct × глубина, #1357/#2163) — отказ
    /// отклоняет вызов целиком, а не только одну ячейку.
    pub(super) async fn guard_patch_preconditions(
        &self,
        board: &str,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<()> {
        if patch.verdict.is_some() && patch.status.is_none() {
            return Err(UsecaseError::Board(
                "verdict requires a status in the same patch — one write = transition + verdict"
                    .into(),
            ));
        }
        if patch.depth.is_some() || patch.direct.is_some() {
            self.guard_class_pair(board, number, patch).await?;
        }
        Ok(())
    }

    /// Классовая пара строки на правке (#2163, было guard_fact_track_edit и
    /// guard_direct_edit #1989): судятся результирующие значения обоих
    /// ключей — значение патча сильнее носителя (#654), статус патча
    /// сильнее текущей стадии. Границы:
    /// - direct + не-Полная глубина несовместимы (direct минует стадии);
    /// - черновик вне пайпа: не-Полная глубина на Draft отклоняется;
    /// - тест-контур закрыт для не-Полной глубины (Testing/Testing review);
    /// - Fast не ставится на строку в Design/Plan review (слово владельца,
    ///   развилка 2 #2163): маршрут Fast без Design — рецепт одной правки
    ///   глубины вместе со статусом In Progress.
    ///
    /// Полная глубина проходит на любой стадии, включая Draft и direct.
    async fn guard_class_pair(
        &self,
        board: &str,
        number: u64,
        patch: &TaskPatch,
    ) -> UsecaseResult<()> {
        // Дисциплина guard_current (#1615): кеш-вид нечитаем — свежее
        // чтение носителя, чтобы только что созданный драфт не проскочил.
        let status = match self.board.row_status(board, number).await? {
            Some(s) if s != Status::Empty => s,
            _ => verifiable_current(
                board,
                number,
                self.board.fresh_row_status(board, number).await?,
            )?,
        };
        let resulting_stage = patch.status.unwrap_or(status);
        let fields = self.fields.load(number).await.map_err(|e| {
            UsecaseError::Board(format!("edit #{number}: class flags unreadable — {e}"))
        })?;
        let carrier_direct = fields.get(naming::F_DIRECT).is_some_and(|v| v == "on");
        let carrier_depth = naming::depth_from_carrier(
            fields.get(naming::F_DEPTH).map(String::as_str),
            fields.get(naming::F_FACT_TRACK).map(String::as_str),
            number,
        );
        let direct = patch.direct.unwrap_or(carrier_direct);
        let depth = patch.depth.unwrap_or(carrier_depth);

        if direct && depth.is_short() {
            return Err(UsecaseError::Board(format!(
                "edit #{number}: direct and a non-full depth are mutually exclusive — a direct row bypasses every stage, so its depth stays full (set depth: \"full\" first, or drop direct)"
            )));
        }
        if let Some(depth_patch) = patch.depth {
            if depth_patch.is_short() {
                if resulting_stage == Status::Draft {
                    return Err(UsecaseError::Board(format!(
                        "edit #{number}: a non-full depth is refused on a Draft row — the draft is outside the pipeline (promote it first, or keep depth: \"full\")"
                    )));
                }
                if matches!(resulting_stage, Status::Testing | Status::ReviewTesting) {
                    return Err(UsecaseError::Board(format!(
                        "edit #{number}: a non-full depth cannot be set inside the testing contour (Testing / Testing review) — leave the test contour first"
                    )));
                }
            }
            if depth_patch == Depth::Fast
                && matches!(resulting_stage, Status::Design | Status::ReviewPlan)
            {
                return Err(UsecaseError::Board(format!(
                    "edit #{number}: depth \"fast\" is refused on a row in Design / Plan review — the fast route has no Design; move the row with task_edit(depth: \"fast\", status: \"In Progress\")"
                )));
            }
        }
        if patch.direct == Some(true) && resulting_stage == Status::Draft {
            return Err(UsecaseError::Board(format!(
                "edit #{number}: direct is refused on a Draft row — promote it first"
            )));
        }
        Ok(())
    }
}
