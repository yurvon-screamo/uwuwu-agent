//! Обслуживание Lance-таблиц после чурна синка (#1436): компакция мелких
//! фрагментов + prune старых версий/файлов. Без обслуживания чурн
//! delete+add каждого тика копит манифесты/фрагменты/deletion-файлы
//! бесконечно — прод-факт #1436: линейный anon-рост кучи, read_version
//! таблицы до 3946, кэши метаданных по путям файлов.

use std::time::Duration;

use lancedb::table::{CompactionOptions, OptimizeAction, OptimizeStats, Table};
use uwuwu_usecase::UsecaseResult;

use super::semantic_backend::err;

/// Ретеншен прод-обслуживания (тик синка = 180с). Минуты, не секунды:
/// конкурентный MCP-поиск читает актуальную версию, окно ретеншена
/// много больше длительности запроса (решение по конкурентности — план #1436).
pub(crate) const PROD_RETENTION: Duration = Duration::from_secs(180);

/// Политика компакции (#2018): порог «фрагмент взрослый» и потолок потоков.
/// Параметр пути обслуживания, как и ретеншен: прод-вызов берёт
/// `PROD_COMPACTION`, интеграционный пин — своё значение (на таблице
/// пина строк единицы, прод-порог там недостижим).
#[derive(Debug, Clone, Copy)]
pub struct CompactionPolicy {
    /// Фрагмент не меньше порога — уже не кандидат на перезапись с соседями.
    pub(crate) target_rows_per_fragment: usize,
    /// Потолок параллельных задач компакции (дефолт крейта — все ядра).
    pub(crate) num_threads: usize,
}

/// Прод-политика (#2018). Дефолт крейта — `target_rows_per_fragment = 1M`
/// строк: на таблице чанков (десяток тысяч строк) кандидатом оказывается
/// КАЖДЫЙ фрагмент, и компакция каждый синк переписывает таблицу целиком
/// (~100 МБ Arrow/Lance-буферов на прогон). glibc возвращает эти буферы не
/// в ОС, а в свободные чанки арен: занято 15 МБ, свободно 1090 МБ при RSS
/// 1.2 ГБ (прод-факт #2018). Порог 2048 строк держит семейство фрагментов
/// малым (десятки тысяч строк — единицы фрагментов), а прогон компакции —
/// в пределах одного фрагмента.
pub(crate) const PROD_COMPACTION: CompactionPolicy = CompactionPolicy {
    target_rows_per_fragment: 2048,
    num_threads: 2,
};

impl CompactionPolicy {
    fn options(self) -> CompactionOptions {
        CompactionOptions {
            target_rows_per_fragment: self.target_rows_per_fragment,
            num_threads: Some(self.num_threads),
            ..CompactionOptions::default()
        }
    }
}

/// Компакция + prune одной таблицы. `delete_unverified: true` — том
/// однопроцессный (Railway-сервис один; стенды/e2e — tempdir), WARNING
/// крейта покрыт гарантией: без флага prune не удаляет unverified-файлы
/// моложе 7 дней и «ретеншен — минуты» не чистит файлы, а с ними кэши
/// метаданных по путям (половина механизма #1436).
///
/// Возвращает статы прогона (тестовый шов #2018: `fragments_removed`
/// отличает «слили мелкие» от «переписали всю таблицу»); прод-вызов
/// статы не читает — они уже в событии `semantic.maintain`.
pub(crate) async fn maintain_table(
    table: Table,
    label: &str,
    older_than: Duration,
    policy: CompactionPolicy,
) -> UsecaseResult<OptimizeStats> {
    let compaction = table
        .optimize(OptimizeAction::Compact {
            options: policy.options(),
            remap_options: None,
        })
        .await
        .map_err(|e| err(format!("compact {label}: {e}")))?;
    let prune_retention = chrono::Duration::from_std(older_than)
        .map_err(|e| err(format!("retention {label}: {e}")))?;
    let prune = table
        .optimize(OptimizeAction::Prune {
            older_than: Some(prune_retention),
            delete_unverified: Some(true),
            error_if_tagged_old_versions: None,
        })
        .await
        .map_err(|e| err(format!("prune {label}: {e}")))?;
    let version = table
        .version()
        .await
        .map_err(|e| err(format!("version {label}: {e}")))?;
    tracing::info!(
        event = "semantic.maintain",
        table = label,
        version = version,
        compaction = ?compaction.compaction,
        prune = ?prune.prune,
        "Lance table maintained"
    );
    Ok(OptimizeStats {
        compaction: compaction.compaction,
        prune: prune.prune,
    })
}

/// Возврат свободных страниц аллокатора операционной системе (#2018).
/// glibc держит освобождённые буферы в аренах потоков: прод-факт — занято
/// 15 МБ, свободно 1090 МБ при RSS 1.2 ГБ. `malloc_trim(0)` отдаёт
/// верхушки хэпов и полностью свободные хэпы. Замер на проде: −69 МБ из
/// 171 свободных — возвращается не всё, поэтому источник ступеней лечит
/// политика компакции, а это страховка после каждого прогона.
#[cfg(target_env = "gnu")]
pub(crate) fn trim_allocator() -> Option<i32> {
    extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    // SAFETY: штатный API glibc, pad = 0 — «отдать всё, что можно».
    Some(unsafe { malloc_trim(0) })
}

/// Не-glibc (musl/macOS): рычага нет — молчим, обслуживание живёт как раньше.
#[cfg(not(target_env = "gnu"))]
pub(crate) fn trim_allocator() -> Option<i32> {
    None
}
