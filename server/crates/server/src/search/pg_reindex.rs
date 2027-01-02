//! Переиндексация одного слага в одной транзакции (uwuwu#3297): чанки
//! документа пишутся одним DELETE и одним INSERT … SELECT FROM unnest
//! вместо DELETE и INSERT на каждый изменившийся чанк (28 тыс. одиночных
//! вставок в pg_stat_statements за окно статистики). Вынесено из
//! pg_backend.rs (лимит размера файла).

use super::pg_backend::PgSemanticBackend;
use crate::db;
use std::collections::HashMap;
use uwuwu_usecase::UsecaseResult;

impl PgSemanticBackend {
    /// Дедуп (#2612): чанк с неизменным текстом не переписывается и не
    /// переэмбеддивается — эмбеддинг платится только за новые/изменившиеся
    /// тексты, кортежи неизменных остаются на месте (иначе каждый тик с
    /// правкой одного абзаца переплачивал DELETE+INSERT всех чанков дока
    /// и повторный эмбеддинг каждого через Ollama).
    pub(super) async fn reindex(
        &self,
        slug: &str,
        texts: Vec<String>,
        hash: &str,
    ) -> UsecaseResult<()> {
        let mut client = crate::db::checkout(&self.pool, "search.pg_backend")
            .await
            .map_err(db::map_err)?;
        let existing_rows = client
            .query(
                "SELECT idx, text FROM search_chunks WHERE slug = $1",
                &[&slug],
            )
            .await
            .map_err(db::map_err)?;
        let existing: HashMap<i32, String> = existing_rows
            .iter()
            .map(|r| (r.get::<_, i32>(0), r.get::<_, String>(1)))
            .collect();
        // Позиции, которые надо (пере)эмбеддить и переписать: индекса нет
        // в хранилище либо текст на той же позиции другой.
        let changed: Vec<usize> = texts
            .iter()
            .enumerate()
            .filter(|(idx, text)| existing.get(&(*idx as i32)) != Some(*text))
            .map(|(idx, _)| idx)
            .collect();
        let vectors: Vec<Vec<f32>> = if changed.is_empty() {
            Vec::new()
        } else {
            let docs: Vec<(String, String)> = changed
                .iter()
                .map(|&idx| (slug.to_string(), texts[idx].clone()))
                .collect();
            self.embeddings.embed_docs(&docs).await?
        };
        let tx = client.transaction().await.map_err(db::map_err)?;
        db::set_local_timeouts(&tx).await?;
        // Хвост за концом нового набора сносится; изменившиеся позиции
        // перезаписываются (DELETE тех же idx ниже, конфликт PK исключён).
        let len = texts.len() as i32;
        let has_tail = existing.keys().any(|idx| *idx >= len);
        if !changed.is_empty() || has_tail {
            let idxs: Vec<i32> = changed.iter().map(|&i| i as i32).collect();
            let params: [&(dyn tokio_postgres::types::ToSql + Sync); 3] = [&slug, &idxs, &len];
            tx.execute(
                "DELETE FROM search_chunks WHERE slug = $1 AND (idx = ANY($2) OR idx >= $3)",
                &params,
            )
            .await
            .map_err(db::map_err)?;
        }
        self.insert_changed(&tx, slug, &changed, &texts, &vectors)
            .await?;
        tx.execute(
            "INSERT INTO search_meta (slug, doc_hash) VALUES ($1, $2) \
             ON CONFLICT (slug) DO UPDATE SET doc_hash = EXCLUDED.doc_hash",
            &[&slug, &hash],
        )
        .await
        .map_err(db::map_err)?;
        tx.commit().await.map_err(db::map_err)?;
        Ok(())
    }
}

impl PgSemanticBackend {
    /// Вставка изменившихся чанков пакетами по 200 (uwuwu#3185): один
    /// стейтмент на весь документ упирался в statement_timeout 5 с
    /// (E57014 кластерами 23–29.12.2026); пакет — единица бюджета
    /// стейтмента, транзакция и результат те же.
    async fn insert_changed(
        &self,
        tx: &tokio_postgres::Transaction<'_>,
        slug: &str,
        changed: &[usize],
        texts: &[String],
        vectors: &[Vec<f32>],
    ) -> UsecaseResult<()> {
        for (n, batch) in vectors.chunks(200).enumerate() {
            let end = ((n + 1) * 200).min(changed.len());
            let part = &changed[n * 200..end];
            let idxs: Vec<i32> = part.iter().map(|&i| i as i32).collect();
            let chunk_texts: Vec<String> = part.iter().map(|&i| texts[i].clone()).collect();
            let literals: Vec<String> = batch
                .iter()
                .map(|v| {
                    format!(
                        "[{}]",
                        v.iter()
                            .map(|f| f.to_string())
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                })
                .collect();
            let params: [&(dyn tokio_postgres::types::ToSql + Sync); 4] =
                [&slug, &idxs, &chunk_texts, &literals];
            tx.execute(
                concat!(
                    "INSERT INTO search_chunks (slug, idx, text, embedding) ",
                    "SELECT $1, i, t, e::halfvec ",
                    "FROM unnest($2::int[], $3::text[], $4::text[]) AS a(i, t, e)"
                ),
                &params,
            )
            .await
            .map_err(db::map_err)?;
        }
        Ok(())
    }
}
