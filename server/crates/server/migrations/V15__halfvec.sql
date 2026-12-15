-- halfvec вместо vector (#2612): эмбеддинг 768 dims float32 -> float16,
-- TOAST и HNSW-индекс ужмёны вдвое (память Railway = биллинг по cgroup).
-- CREATE INDEX не-конкурентный: короткая блокировка записей на буте под
-- advisory lock приемлема (41k строк), старые контейнеры на rolling
-- deploy видят расхождение размерности громко (ensure_dims).
DROP INDEX search_chunks_embedding_hnsw;

ALTER TABLE search_chunks
    ALTER COLUMN embedding TYPE halfvec(768)
    USING embedding::halfvec(768);

CREATE INDEX search_chunks_embedding_hnsw
    ON search_chunks USING hnsw (embedding halfvec_cosine_ops)
    WITH (m = 16, ef_construction = 64);
