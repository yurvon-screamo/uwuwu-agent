CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE search_chunks (
    slug text NOT NULL,
    idx integer NOT NULL,
    text text NOT NULL,
    embedding vector(768) NOT NULL,
    tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple', text)) STORED,
    PRIMARY KEY (slug, idx)
);

CREATE INDEX search_chunks_embedding_hnsw
    ON search_chunks USING hnsw (embedding vector_cosine_ops)
    WITH (m = 16, ef_construction = 64);

CREATE INDEX search_chunks_tsv_gin ON search_chunks USING gin (tsv);

CREATE TABLE search_meta (
    slug text PRIMARY KEY,
    doc_hash text NOT NULL
);
