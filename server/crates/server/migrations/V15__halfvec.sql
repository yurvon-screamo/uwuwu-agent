-- halfvec вместо vector (#2612): эмбеддинг 768 dims float32 -> float16,
-- TOAST и HNSW-индекс ужмёны вдвое (память Railway = биллинг по cgroup).
-- CREATE INDEX не-конкурентный: короткая блокировка записей на буте под
-- advisory lock приемлема (41k строк), старые контейнеры на rolling
-- deploy видят расхождение размерности громко (ensure_dims).
DROP INDEX search_chunks_embedding_hnsw;

ALTER TABLE search_chunks
    ALTER COLUMN embedding TYPE halfvec(768)
    USING embedding::halfvec(768);

-- Параллельный билд индекса на проде умирает: DSM-сегмент 64 MB не
-- влезает в /dev/shm контейнера Railway («could not resize shared
-- memory segment ... No space left on device», деплой #2612 15.12).
-- Один воркер билдит медленнее, но без общей памяти; на 41k строках
-- разница — секунды.
SET max_parallel_maintenance_workers = 0;

CREATE INDEX search_chunks_embedding_hnsw
    ON search_chunks USING hnsw (embedding halfvec_cosine_ops)
    WITH (m = 16, ef_construction = 64);
